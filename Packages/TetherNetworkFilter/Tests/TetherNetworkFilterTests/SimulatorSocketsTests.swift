import Darwin
import Foundation
import Testing
@testable import SimulatorOwner

/// These read the sockets of the test's own process and give it a made-up place in the process tree.
struct SimulatorSocketsTests {
    private let root = ProcessIdentity(pid: 200, parent: 1, user: 501, birth: 35, name: "launchd_sim")
    private var app: ProcessIdentity { ProcessIdentity(pid: getpid(), parent: 200, user: 501, birth: 40, name: "app") }

    private func owns(_ socket: LoopbackSocket, by tree: [ProcessIdentity]? = nil) -> Bool {
        let nodes = Dictionary(uniqueKeysWithValues: (tree ?? [root, app]).map { ($0.pid, $0) })
        return SimulatorSockets.owns(socket, root: root, processes: [getpid()]) { nodes[$0] }
    }

    @Test(arguments: [false, true])
    func bothEndsOfAConnectionAreTheirOwn(ipv6: Bool) throws {
        let listener = try TestSocket(listeningOn: ipv6 ? "::1" : "127.0.0.1")
        #expect(owns(LoopbackSocket(ipv6: ipv6, localPort: listener.port, remotePort: nil)))
        #expect(!owns(LoopbackSocket(ipv6: !ipv6, localPort: listener.port, remotePort: nil)))

        let client = try TestSocket(connectingTo: listener.port, ipv6: ipv6)
        #expect(owns(LoopbackSocket(ipv6: ipv6, localPort: client.port, remotePort: listener.port)))
        #expect(!owns(LoopbackSocket(ipv6: ipv6, localPort: listener.port, remotePort: client.port)), "nobody accepted it yet")
        let accepted = try listener.accept()
        #expect(owns(LoopbackSocket(ipv6: ipv6, localPort: listener.port, remotePort: client.port)))
        #expect(!owns(LoopbackSocket(ipv6: !ipv6, localPort: listener.port, remotePort: client.port)))
        #expect(!owns(LoopbackSocket(ipv6: ipv6, localPort: client.port, remotePort: nil)), "it does not listen")
        withExtendedLifetime(accepted) {}
    }

    @Test func aServerOnEveryAddressAnswersOnBothLoopbacks() throws {
        let both = try TestSocket(listeningOn: "::")
        #expect(owns(LoopbackSocket(ipv6: false, localPort: both.port, remotePort: nil)))
        #expect(owns(LoopbackSocket(ipv6: true, localPort: both.port, remotePort: nil)))
        let client = try TestSocket(connectingTo: both.port, ipv6: false)
        let accepted = try both.accept()
        #expect(owns(LoopbackSocket(ipv6: false, localPort: both.port, remotePort: client.port)))
        withExtendedLifetime(accepted) {}

        let old = try TestSocket(listeningOn: "0.0.0.0")
        #expect(owns(LoopbackSocket(ipv6: false, localPort: old.port, remotePort: nil)))
        #expect(!owns(LoopbackSocket(ipv6: true, localPort: old.port, remotePort: nil)))
    }

    @Test func aProcessOutsideTheSimulatorOwnsNothing() throws {
        let listener = try TestSocket(listeningOn: "127.0.0.1")
        let socket = LoopbackSocket(ipv6: false, localPort: listener.port, remotePort: nil)
        func app(parent: pid_t, birth: UInt64 = 40, user: uid_t = 501) -> ProcessIdentity {
            ProcessIdentity(pid: getpid(), parent: parent, user: user, birth: birth, name: "app")
        }
        let other = ProcessIdentity(pid: 300, parent: 1, user: 501, birth: 36, name: "launchd_sim")
        let reused = ProcessIdentity(pid: 200, parent: 1, user: 501, birth: 37, name: "launchd_sim")
        #expect(owns(socket))
        #expect(!owns(socket, by: [root, app(parent: 1)]), "a process of the Mac")
        #expect(!owns(socket, by: [root, other, app(parent: 300)]), "a process of another simulator")
        #expect(!owns(socket, by: [reused, app(parent: 200)]), "a simulator started since")
        #expect(!owns(socket, by: [root, app(parent: 200, birth: 30)]), "older than its parent")
        #expect(!owns(socket, by: [root, app(parent: 200, user: 502)]), "another user's process")
    }

    @Test func aNumberGivenToANewProcessMeanwhileOwnsNothing() throws {
        let listener = try TestSocket(listeningOn: "127.0.0.1")
        let socket = LoopbackSocket(ipv6: false, localPort: listener.port, remotePort: nil)
        var looks = 0
        let owned = SimulatorSockets.owns(socket, root: root, processes: [getpid()]) { pid in
            guard pid == getpid() else { return root }
            looks += 1
            return ProcessIdentity(pid: pid, parent: 200, user: 501, birth: looks > 2 ? 41 : 40, name: "app")
        }
        #expect(!owned)
        #expect(looks == 3)
    }

    @Test func aSimulatorThatDoesNotRunOwnsNothing() throws {
        let listener = try TestSocket(listeningOn: "127.0.0.1")
        let socket = LoopbackSocket(ipv6: false, localPort: listener.port, remotePort: nil)
        #expect(!SimulatorSockets.owns(socket, device: UUID()))
    }
}

/// A TCP socket that closes with its value.
private final class TestSocket {
    let file: Int32
    let port: UInt16

    init(listeningOn address: String) throws {
        let ipv6 = address.contains(":")
        file = try Self.open(ipv6: ipv6)
        try Self.withAddress(address, port: 0, ipv6: ipv6) { [file] in bind(file, $0, $1) }
        try #require(listen(file, 4) == 0)
        port = try Self.localPort(file)
    }

    init(connectingTo port: UInt16, ipv6: Bool) throws {
        file = try Self.open(ipv6: ipv6)
        try Self.withAddress(ipv6 ? "::1" : "127.0.0.1", port: port, ipv6: ipv6) { [file] in connect(file, $0, $1) }
        self.port = try Self.localPort(file)
    }

    private init(file: Int32) throws {
        try #require(file >= 0)
        self.file = file
        port = try Self.localPort(file)
    }

    deinit { close(file) }

    func accept() throws -> TestSocket { try TestSocket(file: Darwin.accept(file, nil, nil)) }

    private static func open(ipv6: Bool) throws -> Int32 {
        let file = socket(ipv6 ? AF_INET6 : AF_INET, SOCK_STREAM, 0)
        try #require(file >= 0)
        if ipv6 {
            var only: Int32 = 0
            try #require(setsockopt(file, IPPROTO_IPV6, IPV6_V6ONLY, &only, socklen_t(MemoryLayout<Int32>.size)) == 0)
        }
        return file
    }

    private static func withAddress(
        _ text: String, port: UInt16, ipv6: Bool, _ call: (UnsafePointer<sockaddr>, socklen_t) -> Int32
    ) throws {
        var storage = sockaddr_storage()
        let length = ipv6 ? MemoryLayout<sockaddr_in6>.size : MemoryLayout<sockaddr_in>.size
        let result = withUnsafeMutablePointer(to: &storage) { pointer in
            if ipv6 {
                pointer.withMemoryRebound(to: sockaddr_in6.self, capacity: 1) {
                    $0.pointee.sin6_family = sa_family_t(AF_INET6)
                    $0.pointee.sin6_port = port.bigEndian
                    _ = inet_pton(AF_INET6, text, &$0.pointee.sin6_addr)
                }
            } else {
                pointer.withMemoryRebound(to: sockaddr_in.self, capacity: 1) {
                    $0.pointee.sin_family = sa_family_t(AF_INET)
                    $0.pointee.sin_port = port.bigEndian
                    _ = inet_pton(AF_INET, text, &$0.pointee.sin_addr)
                }
            }
            return pointer.withMemoryRebound(to: sockaddr.self, capacity: 1) { call($0, socklen_t(length)) }
        }
        try #require(result == 0)
    }

    private static func localPort(_ file: Int32) throws -> UInt16 {
        var storage = sockaddr_storage()
        var length = socklen_t(MemoryLayout<sockaddr_storage>.size)
        let result = withUnsafeMutablePointer(to: &storage) { pointer in
            pointer.withMemoryRebound(to: sockaddr.self, capacity: 1) { getsockname(file, $0, &length) }
        }
        try #require(result == 0)
        // The port is at the same place in both kinds of address.
        return withUnsafeBytes(of: storage) { UInt16(bigEndian: $0.loadUnaligned(fromByteOffset: 2, as: UInt16.self)) }
    }
}

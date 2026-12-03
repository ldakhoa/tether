import Darwin
import Foundation

/// This Mac's IPv4 address on the local network, as a phone on the same Wi-Fi reaches it.
enum LocalNetworkAddress {
    struct Candidate: Equatable {
        var interface: String
        var address: String
    }

    /// The best address: the one the default route leaves from, else `en0`'s, else another
    /// Ethernet or Wi-Fi interface's, else any other. Nil when there is none.
    static func current() -> String? {
        choose(from: candidates(), defaultRouteAddress: defaultRouteAddress())
    }

    static func choose(from candidates: [Candidate], defaultRouteAddress: String?) -> String? {
        if let preferred = defaultRouteAddress, candidates.contains(where: { $0.address == preferred }) {
            return preferred
        }
        if let en0 = candidates.first(where: { $0.interface == "en0" }) { return en0.address }
        if let ethernet = candidates.first(where: { $0.interface.hasPrefix("en") }) { return ethernet.address }
        return candidates.first?.address
    }

    /// Interfaces that are up, with an IPv4 address that is not loopback or link-local, and that
    /// are not tunnels (VPNs, AirDrop and the like).
    static func candidates() -> [Candidate] {
        var head: UnsafeMutablePointer<ifaddrs>?
        guard getifaddrs(&head) == 0, let first = head else { return [] }
        defer { freeifaddrs(head) }
        var result: [Candidate] = []
        for entry in sequence(first: first, next: { $0.pointee.ifa_next }) {
            let interface = entry.pointee
            guard let socketAddress = interface.ifa_addr, socketAddress.pointee.sa_family == UInt8(AF_INET) else {
                continue
            }
            let flags = Int32(interface.ifa_flags)
            guard flags & IFF_UP != 0, flags & IFF_RUNNING != 0, flags & IFF_LOOPBACK == 0,
                flags & IFF_POINTOPOINT == 0
            else { continue }
            let name = String(cString: interface.ifa_name)
            guard !isTunnel(name) else { continue }
            let ip = socketAddress.withMemoryRebound(to: sockaddr_in.self, capacity: 1) { $0.pointee.sin_addr }
            guard let address = string(ip), isUsable(ip) else { continue }
            result.append(Candidate(interface: name, address: address))
        }
        return result
    }

    private static let tunnelPrefixes = ["utun", "ipsec", "ppp", "gif", "stf", "awdl", "llw", "anpi", "ap"]

    static func isTunnel(_ name: String) -> Bool {
        tunnelPrefixes.contains { name.hasPrefix($0) }
    }

    /// Not loopback (127/8), link-local (169.254/16) or unspecified (0/8).
    private static func isUsable(_ address: in_addr) -> Bool {
        let host = UInt32(bigEndian: address.s_addr)
        let first = host >> 24
        let second = (host >> 16) & 0xff
        return first != 127 && first != 0 && !(first == 169 && second == 254)
    }

    private static func string(_ address: in_addr) -> String? {
        var address = address
        var buffer = [CChar](repeating: 0, count: Int(INET_ADDRSTRLEN))
        guard inet_ntop(AF_INET, &address, &buffer, socklen_t(buffer.count)) != nil else { return nil }
        return String(decoding: buffer.prefix { $0 != 0 }.map { UInt8(bitPattern: $0) }, as: UTF8.self)
    }

    /// The source address the default route would use, found by "connecting" a UDP socket to a
    /// public address. Connecting a UDP socket sends nothing; it only picks a route.
    static func defaultRouteAddress() -> String? {
        let fd = socket(AF_INET, SOCK_DGRAM, IPPROTO_UDP)
        guard fd >= 0 else { return nil }
        defer { close(fd) }
        var remote = sockaddr_in()
        remote.sin_len = UInt8(MemoryLayout<sockaddr_in>.size)
        remote.sin_family = sa_family_t(AF_INET)
        remote.sin_port = in_port_t(53).bigEndian
        // 192.0.2.1 (TEST-NET-1) is never answered, but the routing table still picks the default route for it.
        remote.sin_addr.s_addr = UInt32(0xC000_0201).bigEndian
        let connected = withUnsafePointer(to: &remote) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                connect(fd, $0, socklen_t(MemoryLayout<sockaddr_in>.size))
            }
        }
        guard connected == 0 else { return nil }
        var local = sockaddr_in()
        var length = socklen_t(MemoryLayout<sockaddr_in>.size)
        let named = withUnsafeMutablePointer(to: &local) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { getsockname(fd, $0, &length) }
        }
        guard named == 0, isUsable(local.sin_addr) else { return nil }
        return string(local.sin_addr)
    }
}

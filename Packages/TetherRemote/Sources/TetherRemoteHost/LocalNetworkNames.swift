#if os(macOS)
import Foundation
import Network
import SystemConfiguration
import TetherRemoteFFI

/// The names other machines on the local network reach this Mac under: its Bonjour host name and
/// the addresses of its network interfaces. Read when asked, so a new address or a renamed Mac
/// counts from the next request.
struct LocalNetworkNames: Sendable, Equatable {
    /// The Mac's local host name with `.local`, lower-cased (`mac-name.local`), or nil when it has
    /// none.
    var localHostName: String?
    /// The addresses of the interfaces that are up, loopback, IPv6 link-local (a browser cannot
    /// open those with a zone) and tailnet addresses (`TailnetNames` has those) left out: IPv4 as
    /// `192.0.2.4`, IPv6 in brackets.
    var addresses: [String]

    init(localHostName: String?, addresses: [String]) {
        self.localHostName = localHostName.flatMap(BrowserHosts.validHost)
        self.addresses = addresses.filter { !remoteIsTailscaleAddress(address: $0) }
    }

    /// The addresses to show for opening the page from another machine: `https://name.local:port/`
    /// first, then one for each IPv4 address on the local network (for devices that do not resolve
    /// `.local` names).
    func pageURLs(port: UInt16) -> [URL] {
        let hosts = [localHostName].compactMap(\.self) + addresses.filter { !$0.hasPrefix("[") && remoteIsLocalNetworkAddress(address: $0) }
        return hosts.compactMap { URL(string: "https://\($0):\(port)/") }
    }

    /// `SCDynamicStoreCopyLocalHostName` with `.local`: the name Bonjour answers for this Mac.
    static func systemLocalHostName() -> String? {
        guard let name = SCDynamicStoreCopyLocalHostName(nil) as String?, !name.isEmpty else { return nil }
        return name + ".local"
    }

    /// The addresses of the interfaces that are up, as described for `addresses`, tailnet
    /// addresses included.
    static func interfaceAddresses() -> [String] {
        interfaces().map(\.address)
    }

    /// The interfaces' addresses as `interfaceAddresses()` lists them, each with its subnet.
    static func interfaces() -> [(address: String, subnet: Subnet?)] {
        var list: UnsafeMutablePointer<ifaddrs>?
        guard getifaddrs(&list) == 0, let first = list else { return [] }
        defer { freeifaddrs(list) }
        var interfaces: [(address: String, subnet: Subnet?)] = []
        for entry in sequence(first: first, next: { $0.pointee.ifa_next }) {
            let flags = Int32(entry.pointee.ifa_flags)
            guard flags & IFF_UP != 0, flags & IFF_LOOPBACK == 0, let address = entry.pointee.ifa_addr else { continue }
            let family = Int32(address.pointee.sa_family)
            guard family == AF_INET || family == AF_INET6, let text = numericHost(address) else { continue }
            let prefix = entry.pointee.ifa_netmask.flatMap { Self.prefixLength(netmask: $0, family: family) }
            let entryText: String
            if family == AF_INET {
                guard IPv4Address(text) != nil else { continue }
                entryText = text
            } else {
                guard !text.contains("%"), let v6 = IPv6Address(text), !v6.isLinkLocal else { continue }
                entryText = "[\(text.lowercased())]"
            }
            guard !interfaces.contains(where: { $0.address == entryText }) else { continue }
            interfaces.append((entryText, prefix.flatMap { Subnet(address: text, prefixLength: $0) }))
        }
        return interfaces
    }

    private static func numericHost(_ address: UnsafeMutablePointer<sockaddr>) -> String? {
        var host = [CChar](repeating: 0, count: Int(NI_MAXHOST))
        guard getnameinfo(address, socklen_t(address.pointee.sa_len), &host, socklen_t(host.count), nil, 0, NI_NUMERICHOST) == 0 else { return nil }
        return String(decoding: host.prefix { $0 != 0 }.map { UInt8(bitPattern: $0) }, as: UTF8.self)
    }

    /// The number of leading one bits of an interface's netmask. The kernel may shorten a
    /// netmask's `sockaddr` to its last non-zero byte (and leave its family unset), so only
    /// `sa_len` bytes are read and the rest count as zero.
    private static func prefixLength(netmask: UnsafeMutablePointer<sockaddr>, family: Int32) -> Int? {
        let length = Int(netmask.pointee.sa_len)
        let raw = UnsafeRawPointer(netmask)
        let bytes = (0..<max(length, 0)).map { raw.load(fromByteOffset: $0, as: UInt8.self) }
        let (offset, count) = family == AF_INET
            ? (MemoryLayout.offset(of: \sockaddr_in.sin_addr)!, 4)
            : (MemoryLayout.offset(of: \sockaddr_in6.sin6_addr)!, 16)
        let mask = (offset..<offset + count).map { $0 < bytes.count ? bytes[$0] : 0 }
        var ones = 0
        for byte in mask {
            if byte == 0xFF {
                ones += 8
            } else {
                ones += (~byte).leadingZeroBitCount
                break
            }
        }
        return ones
    }
}
#endif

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
    /// The addresses of the interfaces that are up, loopback and IPv6 link-local addresses left
    /// out (a browser cannot open those with a zone): IPv4 as `192.0.2.4`, IPv6 in brackets.
    var addresses: [String]

    init(localHostName: String?, addresses: [String]) {
        self.localHostName = localHostName.flatMap(BrowserHosts.validHost)
        self.addresses = addresses
    }

    /// The names now; `localHostName` reads the host name (`systemLocalHostName` in the app).
    static func current(localHostName: () -> String?) -> LocalNetworkNames {
        LocalNetworkNames(localHostName: localHostName(), addresses: interfaceAddresses())
    }

    /// The DNS names the page's certificate is made for: the local host name, then `localhost`.
    var certificateNames: [String] {
        [localHostName, "localhost"].compactMap(\.self)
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

    /// The addresses of the interfaces that are up, as described for `addresses`.
    static func interfaceAddresses() -> [String] {
        var list: UnsafeMutablePointer<ifaddrs>?
        guard getifaddrs(&list) == 0, let first = list else { return [] }
        defer { freeifaddrs(list) }
        var addresses: [String] = []
        for entry in sequence(first: first, next: { $0.pointee.ifa_next }) {
            let flags = Int32(entry.pointee.ifa_flags)
            guard flags & IFF_UP != 0, flags & IFF_LOOPBACK == 0, let address = entry.pointee.ifa_addr else { continue }
            let family = Int32(address.pointee.sa_family)
            guard family == AF_INET || family == AF_INET6 else { continue }
            var host = [CChar](repeating: 0, count: Int(NI_MAXHOST))
            guard getnameinfo(address, socklen_t(address.pointee.sa_len), &host, socklen_t(host.count), nil, 0, NI_NUMERICHOST) == 0 else {
                continue
            }
            let text = String(decoding: host.prefix { $0 != 0 }.map { UInt8(bitPattern: $0) }, as: UTF8.self)
            if family == AF_INET {
                if IPv4Address(text) != nil, !addresses.contains(text) { addresses.append(text) }
            } else {
                guard !text.contains("%"), let v6 = IPv6Address(text), !v6.isLinkLocal else { continue }
                let bracketed = "[\(text.lowercased())]"
                if !addresses.contains(bracketed) { addresses.append(bracketed) }
            }
        }
        return addresses
    }
}
#endif

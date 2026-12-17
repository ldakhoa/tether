#if os(macOS)
import Foundation
import Network
import Synchronization
import TetherRemoteFFI

/// The names other machines on the same Tailscale tailnet reach this Mac under: the addresses
/// Tailscale gave its interface, and its MagicDNS name (`mac-name.example-tailnet.ts.net`) when
/// one was found.
///
/// Tailscale counts as available on this Mac while it has a tailnet address. Nothing here talks
/// to Tailscale beyond reading the interfaces, a reverse lookup of the Mac's own tailnet address
/// and, when that finds no name, `tailscale status --json` (see `TailnetNameResolver`).
public struct TailnetNames: Sendable, Equatable {
    /// The tailnet addresses of the interfaces that are up: IPv4 as `100.64.0.5`, IPv6 in brackets.
    public var addresses: [String]
    /// The MagicDNS name, lower-cased and without the final dot, or nil when none was found.
    public var magicDNSName: String?

    public init(addresses: [String] = [], magicDNSName: String? = nil) {
        self.addresses = addresses
        self.magicDNSName = magicDNSName.flatMap(BrowserHosts.validHost)
    }

    /// Whether this Mac is on a tailnet now.
    public var isAvailable: Bool { !addresses.isEmpty }

    /// The tailnet addresses among `interfaceAddresses`, IPv4 first.
    static func addresses(in interfaceAddresses: [String]) -> [String] {
        let tailnet = interfaceAddresses.filter { remoteIsTailscaleAddress(address: $0) }
        return tailnet.filter { !$0.hasPrefix("[") } + tailnet.filter { $0.hasPrefix("[") }
    }

    /// The hosts to show for opening the page from another machine on the tailnet: the MagicDNS
    /// name first, then each IPv4 address (for a machine that does not use MagicDNS).
    var pageHosts: [String] {
        [magicDNSName].compactMap(\.self) + addresses.filter { !$0.hasPrefix("[") }
    }

    func pageURLs(port: UInt16) -> [URL] {
        pageHosts.compactMap { URL(string: "https://\($0):\(port)/") }
    }

    /// A name a reverse lookup of the Mac's tailnet address returned, if it is a MagicDNS name.
    /// The system resolver may answer from elsewhere (a local DNS server, `/etc/hosts`), so only a
    /// valid host under `ts.net` is taken.
    static func magicDNSName(fromReverseLookup name: String) -> String? {
        guard let host = normalized(name), host.hasSuffix(".ts.net"), host != "ts.net" else { return nil }
        return host
    }

    /// `Self.DNSName` from the output of `tailscale status --json`, when Tailscale is running.
    /// A tailnet with a custom domain names it there too, so any valid host is taken.
    static func magicDNSName(fromStatus data: Data) -> String? {
        struct Status: Decodable {
            struct Node: Decodable {
                var dnsName: String?
                enum CodingKeys: String, CodingKey { case dnsName = "DNSName" }
            }

            var backendState: String?
            var node: Node?
            enum CodingKeys: String, CodingKey {
                case backendState = "BackendState"
                case node = "Self"
            }
        }
        guard let status = try? JSONDecoder().decode(Status.self, from: data),
              status.backendState.map({ $0 == "Running" }) ?? true,
              let name = status.node?.dnsName
        else { return nil }
        return normalized(name)
    }

    private static func normalized(_ name: String) -> String? {
        var host = name.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if host.hasSuffix(".") { host.removeLast() }
        // A name, not an address: `validHost` takes those too.
        guard let valid = BrowserHosts.validHost(host), IPv4Address(valid) == nil, !valid.hasPrefix("[") else { return nil }
        return valid
    }
}

/// Finds this Mac's tailnet addresses and MagicDNS name, and keeps the name it found for the
/// addresses it found it for.
///
/// `current()` never blocks: it reads the interfaces and returns the name kept for them, or none.
/// `refresh()` looks the name up when the addresses changed (and, while none was found, at most
/// once every `retryInterval`), first by a reverse lookup of the Mac's tailnet IPv4 address, which
/// MagicDNS answers, then by asking the `tailscale` command-line tool. Both have a short time
/// limit and run off the caller's thread.
final class TailnetNameResolver: Sendable {
    /// What the resolver reads, replaced by tests.
    struct Sources: Sendable {
        /// The addresses of the interfaces that are up, as `LocalNetworkNames.interfaceAddresses`.
        var interfaceAddresses: @Sendable () -> [String]
        /// The name a reverse lookup of an address returns, or nil.
        var reverseLookup: @Sendable (String) async -> String?
        /// The output of `tailscale status --json`, or nil when there is no tool or it failed.
        var status: @Sendable () async -> Data?

        static let system = Sources(
            interfaceAddresses: { LocalNetworkNames.interfaceAddresses() },
            reverseLookup: { await TailnetNameResolver.reverseLookup($0, timeout: TailnetNameResolver.lookupTimeout) },
            status: { await TailnetNameResolver.runStatus(timeout: TailnetNameResolver.lookupTimeout) }
        )
    }

    /// The most a lookup may take before it counts as having found nothing.
    static let lookupTimeout: TimeInterval = 2
    /// How long after finding no name the resolver looks again for the same addresses.
    static let retryInterval: TimeInterval = 60
    /// Where the `tailscale` tool is: inside the app from the Mac App Store or the standalone
    /// download, then where Homebrew and the open-source package install it.
    static let commandLocations = [
        "/Applications/Tailscale.app/Contents/MacOS/Tailscale",
        "/usr/local/bin/tailscale",
        "/opt/homebrew/bin/tailscale",
    ]

    private struct Found {
        var addresses: [String]
        var name: String?
        var at: Date
    }

    private let sources: Sources
    private let found = Mutex<Found?>(nil)

    init(sources: Sources = .system) {
        self.sources = sources
    }

    /// The tailnet addresses now, with the name found for exactly these addresses.
    func current() -> TailnetNames {
        let addresses = TailnetNames.addresses(in: sources.interfaceAddresses())
        let name = found.withLock { $0?.addresses == addresses ? $0?.name : nil }
        return TailnetNames(addresses: addresses, magicDNSName: name)
    }

    /// The tailnet addresses now, with the name looked up again if they changed.
    func refresh(now: Date = Date()) async -> TailnetNames {
        let addresses = TailnetNames.addresses(in: sources.interfaceAddresses())
        if let kept = found.withLock({ $0 }), kept.addresses == addresses,
           kept.name != nil || now.timeIntervalSince(kept.at) < Self.retryInterval
        {
            return TailnetNames(addresses: addresses, magicDNSName: kept.name)
        }
        let name = addresses.isEmpty ? nil : await lookUpName(addresses: addresses)
        found.withLock { $0 = Found(addresses: addresses, name: name, at: now) }
        return TailnetNames(addresses: addresses, magicDNSName: name)
    }

    private func lookUpName(addresses: [String]) async -> String? {
        for address in addresses where !address.hasPrefix("[") {
            if let name = await sources.reverseLookup(address).flatMap(TailnetNames.magicDNSName(fromReverseLookup:)) {
                return name
            }
        }
        return await sources.status().flatMap(TailnetNames.magicDNSName(fromStatus:))
    }

    // MARK: The system's sources

    /// Where the time limits below end. A queue of its own gets a thread whenever it asks: the
    /// shared queue the work runs on gets no new thread while the Mac is busy with more urgent
    /// work, and a limit waiting there may end only after the work it was meant to cut short.
    private static let deadlines = DispatchQueue(label: "dev.tether.remote.tailnet.deadlines", qos: .userInitiated)

    /// Runs `work` on a background thread and returns its result, or nil if it takes longer than
    /// `timeout` (the work then finishes on its own and its result is dropped).
    static func withTimeout<T: Sendable>(_ timeout: TimeInterval, _ work: @escaping @Sendable () -> T?) async -> T? {
        await withCheckedContinuation { continuation in
            let once = OnceFlag()
            DispatchQueue.global(qos: .utility).async {
                let value = work()
                if once.claim() { continuation.resume(returning: value) }
            }
            deadlines.asyncAfter(deadline: .now() + timeout) {
                if once.claim() { continuation.resume(returning: nil) }
            }
        }
    }

    /// The name the system resolver gives `address` (an IPv4 address), or nil.
    static func reverseLookup(_ address: String, timeout: TimeInterval) async -> String? {
        await withTimeout(timeout) {
            var socketAddress = sockaddr_in()
            socketAddress.sin_len = UInt8(MemoryLayout<sockaddr_in>.size)
            socketAddress.sin_family = sa_family_t(AF_INET)
            guard inet_pton(AF_INET, address, &socketAddress.sin_addr) == 1 else { return nil }
            var host = [CChar](repeating: 0, count: Int(NI_MAXHOST))
            let result = withUnsafePointer(to: &socketAddress) { pointer in
                pointer.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                    getnameinfo($0, socklen_t(MemoryLayout<sockaddr_in>.size), &host, socklen_t(host.count), nil, 0, NI_NAMEREQD)
                }
            }
            guard result == 0 else { return nil }
            return String(decoding: host.prefix { $0 != 0 }.map { UInt8(bitPattern: $0) }, as: UTF8.self)
        }
    }

    /// The output of `tailscale status --json` from the first tool in `commandLocations` that
    /// exists, or nil when there is none, it fails or it takes longer than `timeout`.
    static func runStatus(timeout: TimeInterval) async -> Data? {
        guard let path = commandLocations.first(where: { FileManager.default.isExecutableFile(atPath: $0) }) else { return nil }
        return await withTimeout(timeout + 1) {
            let process = Process()
            process.executableURL = URL(filePath: path)
            process.arguments = ["status", "--json"]
            let output = Pipe()
            process.standardOutput = output
            process.standardError = FileHandle.nullDevice
            process.standardInput = FileHandle.nullDevice
            do { try process.run() } catch { return nil }
            let pid = process.processIdentifier
            let finished = OnceFlag()
            deadlines.asyncAfter(deadline: .now() + timeout) {
                if finished.claim() { kill(pid, SIGTERM) }
            }
            let data = output.fileHandleForReading.readDataToEndOfFile()
            process.waitUntilExit()
            _ = finished.claim()
            return process.terminationStatus == 0 ? data : nil
        }
    }
}
#endif

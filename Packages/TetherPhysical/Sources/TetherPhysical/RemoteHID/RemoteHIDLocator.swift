import Foundation
import Synchronization
import TetherCore
import TetherPhysicalBridge

/// Where a device's HID service listens: the device's address on the CoreDevice tunnel and the
/// service's port there.
struct RemoteHIDEndpoint: Hashable, Sendable {
    var address: String
    var port: UInt16
}

/// Finds the HID service of a device through its CoreDevice tunnel.
///
/// The device lists its services on its RemoteServiceDiscovery port, which changes every time the
/// tunnel comes up and which no command prints. The Mac's `remoted` holds a connection to it for
/// as long as the tunnel is up, though, and `nettop` shows that connection to any user. So the
/// ports `remoted` is connected to on the device's tunnel address are tried together, and the one
/// that answers with a service listing gives the HID service's port. The answer is kept per tunnel
/// address until a connection to it fails.
///
/// `netstat` would show the same connection, but macOS gives it an empty list when it runs on
/// behalf of a process that is not part of the system, such as Tether; `nettop` reads the
/// connections through the network statistics service, which answers either way.
final class RemoteHIDLocator: Sendable {
    /// How long one port may take to list the services.
    static let listingTimeout: TimeInterval = 3

    private let found = Mutex<[String: UInt16]>([:])
    private let readConnections: @Sendable () async throws -> String
    private let readListing: @Sendable (_ address: String, _ port: UInt16) async throws -> [String: TPBRemoteService]

    init(
        readConnections: @escaping @Sendable () async throws -> String = RemoteHIDLocator.remotedConnections,
        readListing: @escaping @Sendable (_ address: String, _ port: UInt16) async throws -> [String: TPBRemoteService] = RemoteHIDLocator.listing
    ) {
        self.readConnections = readConnections
        self.readListing = readListing
    }

    /// The HID service of the device at `tunnelAddress`. Opens no HID connection.
    func endpoint(tunnelAddress: String, deviceName: String) async throws -> RemoteHIDEndpoint {
        if let port = found.withLock({ $0[tunnelAddress] }) {
            return RemoteHIDEndpoint(address: tunnelAddress, port: port)
        }
        let candidates = Self.discoveryPorts(nettop: try await readConnections(), tunnelAddress: tunnelAddress)
        guard !candidates.isEmpty else {
            throw DeviceError.operationFailed(
                "Tether could not find \(deviceName)'s service listing on its CoreDevice tunnel. Unlock the device and try again, or reconnect its cable."
            )
        }
        // Tried together: a port that is not the listing never answers and only times out.
        let port = await withTaskGroup(of: UInt16?.self) { group -> UInt16? in
            for candidate in candidates {
                group.addTask { [readListing] in
                    guard let services = try? await readListing(tunnelAddress, candidate),
                        let port = services[TPBIndigoHIDServiceName]?.port, port != 0
                    else { return nil }
                    return port
                }
            }
            for await port in group {
                if let port {
                    group.cancelAll()
                    return port
                }
            }
            return nil
        }
        guard let port else {
            throw DeviceError.operationFailed(
                "\(deviceName) does not offer its input service (com.apple.coredevice.hid.indigo). Its Developer Disk Image may not be mounted yet: open the device in Xcode's Devices window once, or reconnect it."
            )
        }
        found.withLock { $0[tunnelAddress] = port }
        return RemoteHIDEndpoint(address: tunnelAddress, port: port)
    }

    /// Forgets what was found for `address`, after a connection to it failed: the tunnel may
    /// have come up again with other ports.
    func forget(_ address: String) {
        _ = found.withLock { $0.removeValue(forKey: address) }
    }

    // MARK: Reading nettop

    /// The device ports `remoted` has established connections to on `tunnelAddress`, oldest
    /// connection (lowest local port) first, from `nettop -L 1 -m tcp -n -p remoted -J state`:
    ///
    ///     ,state,
    ///     remoted.368,,
    ///     tcp6 fd00::2.50790<->fd00::1.58268,Established,
    static func discoveryPorts(nettop: String, tunnelAddress: String) -> [UInt16] {
        let wanted = host(tunnelAddress)
        var ports: [(local: Int, remote: UInt16)] = []
        for line in nettop.split(whereSeparator: \.isNewline) {
            let columns = line.split(separator: ",", omittingEmptySubsequences: false)
            guard columns.count >= 2, columns[0].hasPrefix("tcp"), columns[1] == "Established",
                let flow = columns[0].split(separator: " ", maxSplits: 1).last,
                let arrow = flow.range(of: "<->"),
                let local = split(endpoint: flow[..<arrow.lowerBound]),
                let remote = split(endpoint: flow[arrow.upperBound...]),
                host(remote.host) == wanted, let port = UInt16(remote.port)
            else { continue }
            ports.append((Int(local.port) ?? 0, port))
        }
        var seen = Set<UInt16>()
        return ports.sorted { $0.local < $1.local }.map(\.remote).filter { seen.insert($0).inserted }
    }

    /// An address without its interface ("fe80::1%en0" → "fe80::1"), in lower case.
    private static func host(_ address: some StringProtocol) -> String {
        String(address.split(separator: "%", maxSplits: 1).first ?? "").lowercased()
    }

    /// "fd00::1.58268" → ("fd00::1", "58268"): the port follows the last dot.
    private static func split(endpoint: Substring) -> (host: String, port: String)? {
        guard let dot = endpoint.lastIndex(of: ".") else { return nil }
        return (String(endpoint[..<dot]), String(endpoint[endpoint.index(after: dot)...]))
    }

    // MARK: Live implementations

    /// One sample of `remoted`'s TCP connections, with their states.
    @Sendable static func remotedConnections() async throws -> String {
        let output = try await Subprocess.run(
            URL(filePath: "/usr/bin/nettop"),
            arguments: ["-L", "1", "-m", "tcp", "-n", "-x", "-p", "remoted", "-J", "state"],
            timeout: .seconds(10)
        )
        guard output.succeeded else {
            throw DeviceError.operationFailed("Could not list this Mac's connections to its devices: \(output.failureMessage)")
        }
        return output.standardOutputText
    }

    @Sendable static func listing(address: String, port: UInt16) async throws -> [String: TPBRemoteService] {
        try await withCheckedThrowingContinuation { continuation in
            TPBReadServiceListing(address: address, port: port, timeout: listingTimeout) { services, error in
                if let services {
                    continuation.resume(returning: services)
                } else {
                    continuation.resume(throwing: error ?? DeviceError.operationFailed("The device did not list its services."))
                }
            }
        }
    }
}

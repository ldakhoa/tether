import Foundation
import Synchronization
import TetherCore
import TetherPhysicalBridge

/// Where a device service listens: the device's address on the CoreDevice tunnel and the
/// service's port there.
struct RemoteHIDEndpoint: Hashable, Sendable {
    var address: String
    var port: UInt16
}

/// Finds the HID and accessibility services of a device through its CoreDevice tunnel.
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

    private typealias Listing = [String: TPBRemoteService]
    private struct Directory {
        let port: UInt16
        let services: Listing
    }
    private let found = Mutex<[String: Directory]>([:])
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
        guard let directory = try await serviceDirectory(tunnelAddress: tunnelAddress, deviceName: deviceName, fresh: false),
              let port = directory.services[TPBIndigoHIDServiceName]?.port, port != 0 else {
            throw DeviceError.operationFailed(
                "\(deviceName) does not offer its input service (com.apple.coredevice.hid.indigo). Its Developer Disk Image may not be mounted yet: open the device in Xcode's Devices window once, or reconnect it."
            )
        }
        found.withLock { $0[tunnelAddress] = directory }
        return RemoteHIDEndpoint(address: tunnelAddress, port: port)
    }

    /// Verify the device as well as the port. A tunnel address can be reused after a disconnect.
    func accessibilityEndpoint(tunnelAddress: String, deviceName: String, udid: String) async throws -> RemoteHIDEndpoint {
        let unavailable = DeviceError.unsupported("reading the UI tree through the device's accessibility service")
        guard let directory = try await serviceDirectory(tunnelAddress: tunnelAddress, deviceName: deviceName, fresh: true),
              !udid.isEmpty, directory.services.values.first?.deviceUDID?.caseInsensitiveCompare(udid) == .orderedSame else {
            forget(tunnelAddress)
            throw unavailable
        }
        found.withLock { $0[tunnelAddress] = directory }
        guard let service = directory.services[TPBAccessibilityServiceName], service.acceptsDirectConnection,
              service.port != 0 else { throw unavailable }
        return RemoteHIDEndpoint(address: tunnelAddress, port: service.port)
    }

    private func serviceDirectory(tunnelAddress: String, deviceName: String, fresh: Bool) async throws -> Directory? {
        if let cached = found.withLock({ $0[tunnelAddress] }) {
            if !fresh { return cached }
            if let reply = try? await readListing(tunnelAddress, cached.port) {
                return Directory(port: cached.port, services: reply)
            }
            forget(tunnelAddress)
            try Task.checkCancellation()
        }
        let candidates = Self.discoveryPorts(nettop: try await readConnections(), tunnelAddress: tunnelAddress)
        guard !candidates.isEmpty else {
            throw DeviceError.operationFailed(
                "Tether could not find \(deviceName)'s service listing on its CoreDevice tunnel. Unlock the device and try again, or reconnect its cable."
            )
        }
        // Tried together: a port that is not the listing never answers and only times out.
        let listing = await withTaskGroup(of: Directory?.self) { group -> Directory? in
            for candidate in candidates {
                group.addTask { [readListing] in
                    guard let reply = try? await readListing(tunnelAddress, candidate), !reply.isEmpty else { return nil }
                    return Directory(port: candidate, services: reply)
                }
            }
            for await reply in group {
                if let reply {
                    group.cancelAll()
                    return reply
                }
            }
            return nil
        }
        try Task.checkCancellation()
        return listing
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
        let result = Resumer<[String: TPBRemoteService]>()
        return try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { continuation in
                result.set(continuation) {}
                TPBReadServiceListing(address: address, port: port, timeout: listingTimeout) { services, error in
                    if let services {
                        result.resume(.success(services))
                    } else {
                        result.resume(.failure(error ?? DeviceError.operationFailed("The device did not list its services.")))
                    }
                }
            }
        } onCancel: {
            result.resume(.failure(CancellationError()))
        }
    }
}

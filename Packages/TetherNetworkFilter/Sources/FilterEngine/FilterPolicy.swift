import Foundation
import Network
import Synchronization
import TetherNetworkFilter

struct ProcessIdentity: Equatable, Sendable {
    let pid: pid_t
    let parent: pid_t
    let user: uid_t
    let birth: UInt64
    let name: String
}

struct SimulatorRoot: Equatable, Sendable {
    let device: UUID
    let process: ProcessIdentity
}

struct FilterClient: Hashable, Sendable {
    let id = UUID()
    let user: uid_t
}

final class FilterPolicy: Sendable {
    private struct Lease {
        let owner: FilterClient
        let root: SimulatorRoot
        var deadline: ContinuousClock.Instant
    }

    private struct State {
        var clients = Set<FilterClient>()
        var leases: [UUID: Lease] = [:]
        var active = false
    }

    private let state = Mutex(State())
    private let now: @Sendable () -> ContinuousClock.Instant
    static let lifetime: Duration = .seconds(10)

    init(now: @escaping @Sendable () -> ContinuousClock.Instant = { .now }) {
        self.now = now
    }

    func start() {
        state.withLock { $0.active = true }
    }

    func stop() {
        state.withLock { $0 = State() }
    }

    func connect(_ client: FilterClient) -> Bool {
        state.withLock { state in
            guard state.active, client.user != 0, state.clients.count < 128 else { return false }
            return state.clients.insert(client).inserted
        }
    }

    func disconnect(_ client: FilterClient) {
        state.withLock { state in
            state.clients.remove(client)
            state.leases = state.leases.filter { $0.value.owner != client }
        }
    }

    func request(_ operation: FilterOperation, device: UUID, client: FilterClient, root: SimulatorRoot?) -> FilterReport {
        state.withLock { state in
            guard state.active, state.clients.contains(client) else { return .unavailable }
            if operation == .check { return .ready }
            let instant = now()
            state.leases = state.leases.filter { $0.value.deadline > instant }
            if let lease = state.leases[device], lease.owner != client { return .occupied }
            if operation == .bringOnline {
                state.leases.removeValue(forKey: device)
                return .online
            }
            guard let root, root.device == device, root.process.user == client.user,
                  root.process.pid > 1, root.process.name == "launchd_sim", root.process.birth > 0 else {
                state.leases.removeValue(forKey: device)
                return .unidentified
            }
            if state.leases[device]?.root != root { state.leases.removeValue(forKey: device) }
            if operation == .takeOffline {
                guard !state.leases.values.contains(where: { $0.root.process.pid == root.process.pid && $0.root.device != device })
                else { return .unidentified }
                state.leases[device] = Lease(owner: client, root: root, deadline: instant + Self.lifetime)
            } else if operation == .renew {
                state.leases[device]?.deadline = instant + Self.lifetime
            }
            return state.leases[device] == nil ? .online : .offline
        }
    }

    static func exempt(host: NWEndpoint.Host, port: UInt16, udp: Bool) -> Bool {
        if udp && port == 53 { return true }
        switch host {
        case .ipv4(let address): return address.rawValue.first == 127
        case .ipv6(let address): return address.isLoopback || (address.isIPv4Mapped && address.asIPv4?.rawValue.first == 127)
        case .name(let name, _): return ["localhost", "localhost."].contains(name.lowercased())
        @unknown default: return true
        }
    }

    func hasLease(for user: uid_t) -> Bool {
        state.withLock { state in
            let instant = now()
            return state.leases.values.contains { $0.owner.user == user && $0.deadline > instant }
        }
    }

    func blocks(pid: pid_t, user: uid_t, process: (pid_t) -> ProcessIdentity?) -> Bool {
        guard pid > 1, hasLease(for: user) else { return false }
        var current = pid
        var childBirth = UInt64.max
        for _ in 0..<64 {
            guard let entry = process(current), entry.pid == current, entry.user == user,
                  entry.birth > 0, entry.birth <= childBirth else { return false }
            if entry.name == "launchd_sim" {
                return state.withLock { state in
                    let instant = now()
                    return state.leases.values.contains { $0.root.process == entry && $0.deadline > instant }
                }
            }
            guard entry.parent > 1, entry.parent != current else { return false }
            childBirth = entry.birth
            current = entry.parent
        }
        return false
    }
}

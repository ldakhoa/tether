#if os(macOS)
import Foundation
import TetherCore
import TetherNetworkFilter
import TetherRemoteKit

actor BrowserSimulatorNetwork {
    static let tool = "simulator_network"

    private final class Lease: Sendable {
        let id = UUID()
        let channel: any FilterChannel
        let access: SessionAccessGrant
        let tools: SessionAccessGrant
        let session: any DeviceSession

        init(channel: any FilterChannel, access: SessionAccessGrant, tools: SessionAccessGrant, session: any DeviceSession) {
            self.channel = channel
            self.access = access
            self.tools = tools
            self.session = session
            access.whenRevoked(id) { channel.close() }
            tools.whenRevoked(id) { channel.close() }
        }

        var valid: Bool { access.isValid && tools.isValid && !session.remoteAccessEnded }

        deinit {
            access.removeHandler(id)
            tools.removeHandler(id)
            channel.close()
        }
    }

    private let connect: @Sendable () -> (any FilterChannel)?
    private let renewal: Duration
    private var leases: [UUID: Lease] = [:]
    private var renewals: [UUID: Task<Void, Never>] = [:]
    private var pending: Set<UUID> = []

    init(renewal: Duration = .seconds(3), connect: @escaping @Sendable () -> (any FilterChannel)? = { SystemFilterChannel() }) {
        self.renewal = renewal
        self.connect = connect
    }

    static func operation(_ arguments: String) throws -> FilterOperation {
        guard arguments.utf8.count <= 128,
              let match = arguments.wholeMatch(of: /[ \t\n\r]*\{[ \t\n\r]*(?:"offline"[ \t\n\r]*:[ \t\n\r]*(true|false)[ \t\n\r]*)?\}[ \t\n\r]*/) else {
            throw RemoteToolRefusal("Specify only whether to take this simulator offline.")
        }
        guard let offline = match.1 else { return .read }
        return offline == "true" ? .takeOffline : .bringOnline
    }

    func prepareReplay(_ call: RemoteToolCall, session: any DeviceSession, access: SessionAccessGrant,
                       tools: SessionAccessGrant) async throws {
        let device = session.device
        guard device.kind == .simulator, device.platform == .iOS || device.platform == .iPadOS,
              device.id.rawValue == call.deviceID, device.state == .booted, let identifier = UUID(uuidString: call.deviceID),
              !session.remoteAccessEnded, access.isValid, tools.isValid, !Task.isCancelled,
              !pending.contains(identifier) else { throw RemoteToolRefusal("Check the simulator network before replay.") }
        guard let lease = leases[identifier] else {
            // The extension may still hold a previous block after a lost reply
            // or channel invalidation. A fresh reader must never adopt or lift it.
            guard let channel = connect() else { throw RemoteToolRefusal("Check the simulator network before replay.") }
            pending.insert(identifier)
            defer { pending.remove(identifier) }
            let reader = Lease(channel: channel, access: access, tools: tools, session: session)
            let report = await reader.channel.request(.read, device: identifier)
            guard reader.valid, !Task.isCancelled, report == .online else {
                throw RemoteToolRefusal("The Mac could not confirm this simulator is online. Check its network before replay.")
            }
            return
        }
        guard lease.session === session, lease.access === access, lease.tools === tools else {
            throw RemoteToolRefusal("Another session controls this simulator’s network.")
        }
        var request = call
        request.tool = Self.tool
        request.argumentsJSON = #"{"offline":false}"#
        let output = try await run(request, session: session, access: access, tools: tools)
        guard output.text == #"{"offline":false}"# else { throw RemoteToolRefusal("This simulator is still offline.") }
    }

    func run(_ call: RemoteToolCall, session: any DeviceSession, access: SessionAccessGrant,
             tools: SessionAccessGrant) async throws -> RemoteToolOutput {
        let device = session.device
        guard call.tool == Self.tool, device.kind == .simulator, device.platform == .iOS || device.platform == .iPadOS,
              device.state == .booted, device.id.rawValue == call.deviceID, let identifier = UUID(uuidString: call.deviceID),
              !session.remoteAccessEnded, access.isValid, tools.isValid, !Task.isCancelled else {
            throw RemoteToolRefusal("Network control needs the current holder of a running iPhone or iPad simulator.")
        }
        let operation = try Self.operation(call.argumentsJSON)
        guard pending.insert(identifier).inserted else {
            throw RemoteToolRefusal("A network change is already in progress. Check again.", code: .busy)
        }
        defer { pending.remove(identifier) }
        await renewals[identifier]?.value
        guard access.isValid, tools.isValid, !Task.isCancelled, !session.remoteAccessEnded else {
            throw RemoteToolRefusal("The session ended before the network change started.")
        }
        if let existing = leases[identifier], !existing.valid || existing.session !== session || existing.access !== access || existing.tools !== tools {
            existing.channel.close()
            leases[identifier] = nil
        }
        let lease: Lease
        if let existing = leases[identifier] {
            lease = existing
        } else {
            guard let channel = connect() else {
                throw RemoteToolRefusal("Simulator network control needs a signed Tether host and the approved Tether Network filter.")
            }
            lease = Lease(channel: channel, access: access, tools: tools, session: session)
        }
        let report = await lease.channel.request(operation, device: identifier)
        guard lease.valid, !Task.isCancelled else {
            leases[identifier] = nil
            throw RemoteToolRefusal("The session ended before the network change was confirmed.")
        }
        if report != .offline { leases[identifier] = nil }
        switch report {
        case .offline:
            if leases[identifier] == nil {
                leases[identifier] = lease
                monitor(identifier, leaseID: lease.id)
            }
            return RemoteToolOutput(text: #"{"offline":true}"#)
        case .online:
            return RemoteToolOutput(text: #"{"offline":false}"#)
        case .occupied:
            throw RemoteToolRefusal("Another session controls this simulator’s network. Check again when it ends.")
        case .unidentified:
            throw RemoteToolRefusal("The Mac could not identify this simulator’s processes. Restart the simulator and try again.")
        case .incompatible:
            throw RemoteToolRefusal("Update Tether Network and the Tether host to matching versions.")
        case .ready, .unavailable:
            throw RemoteToolRefusal("The Mac could not confirm the network state. Check that Tether Network is approved and enabled.")
        }
    }

    private func monitor(_ device: UUID, leaseID: UUID) {
        Task { [weak self, renewal] in
            while !Task.isCancelled {
                do { try await Task.sleep(for: renewal) } catch { return }
                guard await self?.renew(device, leaseID: leaseID) == true else { return }
            }
        }
    }

    private func renew(_ device: UUID, leaseID: UUID) async -> Bool {
        guard let lease = leases[device], lease.id == leaseID else { return false }
        if pending.contains(device) { return true }
        guard lease.valid else {
            leases[device] = nil
            return false
        }
        let check = Task {
            let report = await lease.channel.request(.renew, device: device)
            if report != .offline || !lease.valid {
                lease.channel.close()
                leases[device] = nil
            }
        }
        renewals[device] = check
        await check.value
        renewals[device] = nil
        return leases[device] === lease
    }
}
#endif

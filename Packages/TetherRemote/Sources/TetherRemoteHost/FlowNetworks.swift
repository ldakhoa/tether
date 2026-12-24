#if os(macOS)
import Foundation
import TetherCore
import TetherRemoteKit

/// The network of simulators that named agents hold, for the `network` steps of their flows. It
/// uses the filter that browsers use, under the same permission of this Mac's owner
/// (`RemoteControlServer.setAllowsSimulatorNetwork`).
public actor FlowNetworks {
    public enum Request: Sendable { case check, offline, online }

    /// A simulator's network, as the filter read it.
    public struct State: Sendable, Equatable {
        /// Whether it was offline when the request came.
        public let wasOffline: Bool
        public let offline: Bool

        public init(wasOffline: Bool, offline: Bool) {
            self.wasOffline = wasOffline
            self.offline = offline
        }
    }

    typealias Control = @Sendable () -> (BrowserSimulatorNetwork, SessionAccessGrant)?

    /// One hold's access to the filter. Its end lifts a block that is still there.
    private struct Hold {
        let owner: String
        let access: SessionAccessGrant
        let session: any DeviceSession
    }

    private let registry: DeviceRegistry
    private let sessions: DeviceSessions
    private let control: Control
    private var holds: [String: Hold] = [:]

    public init(registry: DeviceRegistry, sessions: DeviceSessions, server: RemoteControlServer) {
        self.init(registry: registry, sessions: sessions) { [weak server] in server?.simulatorNetwork }
    }

    init(registry: DeviceRegistry, sessions: DeviceSessions, control: @escaping Control) {
        self.registry = registry
        self.sessions = sessions
        self.control = control
    }

    /// Nil when the simulator cannot be cut off here, or its state cannot be read.
    public func handle(device: String, owner: String, request: Request) async -> State? {
        guard let (network, permission) = control(), let hold = await access(to: device, for: owner) else { return nil }
        func run(_ arguments: String) async throws -> Bool {
            let call = RemoteToolCall(clientID: owner, clientName: "Fleet", deviceID: device,
                                      tool: BrowserSimulatorNetwork.tool, argumentsJSON: arguments)
            let answer = try await network.run(call, session: hold.session, access: hold.access, tools: permission)
            switch answer.text {
            case #"{"offline":true}"#: return true
            case #"{"offline":false}"#: return false
            default: throw RemoteToolRefusal("The Mac could not confirm the network state.")
            }
        }
        do {
            if request == .check {
                let call = RemoteToolCall(clientID: owner, clientName: "Fleet", deviceID: device,
                                          tool: "flow_step", argumentsJSON: "{}")
                try await network.prepareReplay(call, session: hold.session, access: hold.access, tools: permission)
                return State(wasOffline: false, offline: false)
            }
            // A state that cannot be read is no proof that the simulator stayed offline.
            let wasOffline = (try? await run("{}")) ?? false
            _ = try await run(request == .offline ? #"{"offline":true}"# : #"{"offline":false}"#)
            return State(wasOffline: wasOffline, offline: try await run("{}"))
        } catch {
            return nil
        }
    }

    /// The access of the hold `owner` has on `device`, made with its first request.
    private func access(to device: String, for owner: String) async -> Hold? {
        if let hold = holds[device] { return hold.owner == owner ? hold : nil }
        guard let session = try? await registry.session(for: DeviceID(device)) else { return nil }
        // Made while this one waited for the session. It goes only when its hold ends, so a late
        // request of an earlier owner changes nothing for the present one.
        if let hold = holds[device] { return hold.owner == owner ? hold : nil }
        let access = SessionAccessGrant()
        let hold = Hold(owner: owner, access: access, session: session)
        holds[device] = hold
        guard await sessions.cleanUp(device, afterHoldOf: owner, kind: "flowNetwork", { [weak self] in
            access.revoke()
            await self?.forget(device, access)
        }) else {
            access.revoke()
            forget(device, access)
            return nil
        }
        return hold
    }

    private func forget(_ device: String, _ access: SessionAccessGrant) {
        if holds[device]?.access === access { holds[device] = nil }
    }
}
#endif

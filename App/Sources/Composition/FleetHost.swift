import Foundation
import TetherAgent
import TetherCore
import TetherHubLink
import TetherRemoteHost

struct FleetEnrollment: Codable, Sendable, CustomStringConvertible, CustomDebugStringConvertible {
    let origin: String
    private let token: String

    init(address: String, token: String) throws {
        let token = token.trimmingCharacters(in: .whitespacesAndNewlines)
        let prefix = "thub_host_"
        let body = token.dropFirst(prefix.count)
        guard token.hasPrefix(prefix), body.utf8.count == 43,
              body.allSatisfy({ $0.isASCII && ($0.isLetter || $0.isNumber || $0 == "-" || $0 == "_") }) else {
            throw RemoteRefusal("Enter this Mac’s host token from tether hub host add, not a member invitation or API token.")
        }
        origin = try HubLink.origin(of: address)
        self.token = token
    }

    var description: String { origin }
    var debugDescription: String { description }

    func validated() throws -> Self { try Self(address: origin, token: token) }

    func display(_ text: String) -> String {
        String(text.replacingOccurrences(of: token, with: "[redacted]")
            .components(separatedBy: .controlCharacters).joined(separator: " ").prefix(320))
    }

    func link(server: RemoteControlServer, load: MacLoad, agents: TetherAgentServer) throws -> HubLink {
        try HubLink(server: server, hub: origin, token: token, load: load, agents: agents)
    }
}

protocol FleetLink: Sendable {
    func setAllowsAgents(_ allowed: Bool)
    func statusUpdates() -> AsyncStream<HubLinkStatus>
    func events() -> AsyncStream<HubLinkEvent>
    func start()
    func stop() async
}

extension HubLink: FleetLink {}

struct FleetConnection: Sendable {
    let service: any RemoteControlService
    let link: any FleetLink
    let sessions: DeviceSessions
    var usb: FleetUSBDevices?

    func sharedID(_ deviceID: String) -> String? {
        guard let usb else { return deviceID }
        return usb.remoteID(for: deviceID)
    }
}

actor FleetHost: AgentDeviceHolds {
    private var connection: FleetConnection?
    private var closed = false

    func activate(_ connection: FleetConnection) async throws {
        guard !closed, self.connection == nil else {
            connection.usb?.reset()
            await connection.link.stop()
            await connection.sessions.endAll()
            throw CancellationError()
        }
        self.connection = connection
    }

    func stop(quitting: Bool = false) async {
        if quitting { closed = true }
        guard let connection else { return }
        self.connection = nil
        connection.usb?.reset()
        connection.service.stop()
        await connection.link.stop()
        await connection.sessions.endAll()
    }

    func agentCall(deviceID: String) async -> String? {
        guard let connection, let shared = connection.sharedID(deviceID) else { return nil }
        return await connection.sessions.agentRefusal(shared)
    }

    func release(deviceID: String) async -> Bool {
        guard let connection, let shared = connection.sharedID(deviceID) else { return false }
        return await connection.sessions.agentDone(shared)
    }

    func beginStart(deviceID: String) async -> AgentStartAnswer {
        guard let sessions = connection?.sessions, connection?.sharedID(deviceID) == deviceID else { return .go(note: nil) }
        switch await sessions.beginStart(deviceID, by: .agent) {
        case .go(let note):
            guard connection?.sessions === sessions else {
                await sessions.endStart(deviceID)
                return .refused("Fleet access changed while this start was waiting. Try again.")
            }
            return .go(note: note)
        case .refused(let sentence): return .refused(sentence)
        }
    }

    func endStart(deviceID: String) async {
        await connection?.sessions.endStart(deviceID)
    }

    /// Without a fleet connection, or for a device the fleet does not share, the agents hold no
    /// session on the device and what they started there runs on as it always did.
    func leaveCleanup(deviceID: String, kind: String, _ cleanup: @escaping @Sendable () async throws -> Void) async -> Bool {
        guard let connection, let shared = connection.sharedID(deviceID) else { return true }
        return await connection.sessions.leaveAgentCleanup(shared, kind: kind, cleanup)
    }

    func removeCleanup(deviceID: String, kind: String) async {
        guard let connection, let shared = connection.sharedID(deviceID) else { return }
        await connection.sessions.removeAgentCleanup(shared, kind: kind)
    }
}

struct FleetHosting: Sendable {
    let host: FleetHost
    let make: @Sendable (FleetEnrollment) async throws -> FleetConnection

    static func live(
        host: FleetHost, backends: [any DeviceBackend], registry: DeviceRegistry, server: TetherAgentServer
    ) -> Self {
        Self(host: host) { enrollment in
            let state = Tether.identity.bundleSupportDirectory()
            try FileManager.default.createDirectory(at: state, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
            let shutdownStore = try SessionShutdownStore(state: state)
            let usb = FleetUSBDevices(registry: registry)
            await registry.observeLifecycle(usb)
            let devices = DeviceRegistry(backends: backends + [usb])
            await devices.start()
            await devices.refresh()
            let load = MacLoad()
            let sessions = await DeviceSessions.serving(
                devices, admission: SessionAdmission(readings: { load.latest() }), shutdownStore: shutdownStore, deviceScope: usb.scope
            )
            usb.bind(to: devices, sessions: sessions)
            let remote = LiveRemoteControl(
                registry: devices, store: MemorySecureStore(),
                toolRunner: AgentToolRunner(server: server, fleetRegistry: registry), sessions: sessions
            )
            do {
                let link = try enrollment.link(server: remote.loaded(), load: load, agents: server)
                return FleetConnection(service: remote, link: link, sessions: sessions, usb: usb)
            } catch {
                await sessions.endAll()
                throw error
            }
        }
    }
}

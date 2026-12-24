import Foundation
import TetherAgent
import TetherCore
import TetherHubLink
import TetherRemoteHost

/// The remote server, the hub and the local agents share one set of device holds. Admission
/// and the hub use readings from the same Mac load monitor even before the link starts.
public struct HostSessions: AgentDeviceHolds {
    public let sessions: DeviceSessions
    private let load: MacLoad

    public init(
        registry: DeviceRegistry, grace: TimeInterval = DeviceSessions.defaultGrace,
        fleetAgentsOnly: Bool = false, afterSingleUse: (@Sendable () -> Void)? = nil,
        admission: SessionAdmission = SessionAdmission(), shutdownStore: SessionShutdownStore? = nil,
        deviceScope: @escaping @Sendable (String) -> SessionDeviceScope = { _ in .full }
    ) async {
        let load = MacLoad()
        self.load = load
        var admission = admission
        admission.readings = { load.latest() }
        admission.pressure = { MemoryPressure.current() }
        sessions = await DeviceSessions.serving(
            registry, grace: grace, fleetAgentsOnly: fleetAgentsOnly, afterSingleUse: afterSingleUse,
            admission: admission, shutdownStore: shutdownStore, deviceScope: deviceScope
        )
    }

    /// Only a server using these sessions can expose them through the hub. The caller
    /// decides whether to offer agents at all and when the link may start.
    public func link(
        server: RemoteControlServer, hub: String, token: String, agents: HubLink.Agents?,
        labPhones: HubLink.LabPhones? = nil, statement: MacStatement = MacStatement(),
        components: HubLink.Components? = nil, updates: HubLink.Updates? = nil, previews: DeviceRegistry? = nil,
        baseline: HubLink.Baseline? = nil, creation: HubLink.Creation? = nil, memory: HubLink.Memory? = nil,
        saving: FleetSave? = nil
    ) throws -> HubLink {
        guard server.deviceSessions === sessions else {
            throw HubLinkError(message: "The Fleet link and its remote server must share device sessions.")
        }
        return try HubLink(server: server, hub: hub, token: token, load: load, agents: agents,
                           labPhones: labPhones, statement: statement, components: components, updates: updates, previews: previews,
                           baseline: baseline, creation: creation, memory: memory, saving: saving)
    }

    public func agentCall(deviceID: String) async -> String? {
        await sessions.agentRefusal(deviceID)
    }

    public func release(deviceID: String) async -> Bool {
        await sessions.agentDone(deviceID)
    }

    public func beginStart(deviceID: String) async -> AgentStartAnswer {
        switch await sessions.beginStart(deviceID, by: .agent) {
        case .go(let note): .go(note: note)
        case .refused(let sentence): .refused(sentence)
        }
    }

    public func endStart(deviceID: String) async {
        await sessions.endStart(deviceID)
    }

    public func claimWork(deviceID: String) async -> AgentWorkAdmission {
        await sessions.claimAgentWork(deviceID)
    }

    public func capacity() async -> MacCapacityReport? {
        await sessions.capacityReport()
    }

    public func use(of deviceID: String) async -> DeviceUse? {
        await sessions.use(of: deviceID)
    }

    public func closing(_ deviceID: String, ending useID: String?, stop: @Sendable () async throws -> Void) async throws {
        try await sessions.whileUnused(deviceID, ending: useID, perform: stop)
    }
}

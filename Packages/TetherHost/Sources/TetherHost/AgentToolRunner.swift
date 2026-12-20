import Foundation
import TetherAgent
import TetherCore
import TetherRemoteHost

/// Runs browser tools, replay steps and uploads through the host's agent server. The
/// server checks each call again and records it under the browser's name.
public final class AgentToolRunner: RemoteAppLogRunner {
    private let server: @Sendable () -> TetherAgentServer?
    private let fleetRegistry: DeviceRegistry?
    private let isAttended: @Sendable () async -> Bool
    private let validateLog: @Sendable (String) async throws -> Void

    /// A little under the host's own limit, so the core stops a slow call and says which.
    private static func coreLimit(for tool: String, asks: Bool) -> Duration {
        RemoteToolLimits.limit(for: tool, asks: asks) - .seconds(5)
    }

    /// The runner for Tether.app, which keeps `server` alive. With `fleetRegistry`, every call
    /// that names a device must name a simulator or emulator in it, and app logs are followed only
    /// then.
    public init(server: TetherAgentServer, fleetRegistry: DeviceRegistry? = nil) {
        self.server = { server }
        self.fleetRegistry = fleetRegistry
        isAttended = { true }
        validateLog = { deviceID in
            guard let fleetRegistry else { throw CancellationError() }
            try await Self.checkFleetDevice(deviceID, in: fleetRegistry)
        }
    }

    /// The runner for the standalone daemon, which holds `server` weakly. The tools that ask the
    /// person are listed only while `isAttended` says someone can answer; the core still checks
    /// approval on each call, so a terminal that goes away after the list was read is no way in.
    public init(server: TetherAgentServer, isAttended: @escaping @Sendable () async -> Bool) {
        self.server = { [weak server] in server }
        fleetRegistry = nil
        self.isAttended = isAttended
        validateLog = { [weak server] _ in
            guard server != nil else { throw CancellationError() }
        }
    }

    /// Refuses `id` unless it is exactly the identifier of one simulator or emulator in `registry`:
    /// not a name, not another spelling, and never a real device.
    public static func checkFleetDevice(_ id: String, in registry: DeviceRegistry) async throws {
        let matches = await registry.devices().filter { $0.id.rawValue.caseInsensitiveCompare(id) == .orderedSame }
        guard id == id.trimmingCharacters(in: .whitespacesAndNewlines), matches.count == 1,
              let device = matches.first, device.id.rawValue == id, device.kind == .simulator || device.kind == .emulator else {
            throw RemoteToolRefusal("Only a simulator or emulator on this Mac can be used through the fleet.")
        }
    }

    /// The server, or `CancellationError` once the daemon has released it.
    private func liveServer() throws -> TetherAgentServer {
        guard let server = server() else { throw CancellationError() }
        return server
    }

    public func validateLogDevice(_ deviceID: String) async throws {
        try await validateLog(deviceID)
    }

    public func tools() async -> [RemoteTool] {
        // Recheck attendance before each listing. RemoteControlServer separately gates
        // the network tools on the person's capture permission.
        let attended = await isAttended()
        return (server()?.remoteTools(networkCapture: true) ?? [])
            .filter { attended || !$0.asksThePerson }
            .map { RemoteTool(name: $0.name, title: $0.title) }
    }

    public func hostTools() async -> Set<String> {
        Set((server()?.remoteTools() ?? []).filter { !$0.takesDevice }.map(\.name))
    }

    public func askingTools() async -> Set<String> {
        Set((server()?.remoteTools() ?? []).filter(\.asksThePerson).map(\.name))
    }

    public func call(_ call: RemoteToolCall) async throws -> RemoteToolOutput {
        let server = try liveServer()
        if let fleetRegistry, !call.deviceID.isEmpty {
            try await Self.checkFleetDevice(call.deviceID, in: fleetRegistry)
        }
        do {
            let output = try await server.callRemoteTool(
                clientID: call.clientID, clientName: call.clientName, deviceID: call.deviceID, tool: call.tool,
                argumentsJSON: call.argumentsJSON,
                timeout: Self.coreLimit(for: call.tool, asks: await askingTools().contains(call.tool)),
                networkCapture: call.allowsNetworkCapture, networkSince: call.networkSince
            )
            return RemoteToolOutput(
                text: output.text,
                images: output.images.map { RemoteToolImage(mimeType: $0.mimeType, data: $0.data) },
                isError: output.isError
            )
        } catch .refused(let message), .failed(let message) {
            throw RemoteToolRefusal(message)
        } catch .cancelled {
            throw CancellationError()
        }
    }
}

extension AgentToolRunner: RemoteRecordingLookup {
    public func runningRecording(on deviceID: String) async throws -> URL? {
        try await liveServer().runningRecording(on: deviceID)
    }
}

extension AgentToolRunner: RemoteFlowRunner {
    public func replay(_ call: RemoteToolCall, permitted: @escaping @Sendable () -> Bool) async throws -> String {
        let server = try liveServer()
        if let fleetRegistry { try await Self.checkFleetDevice(call.deviceID, in: fleetRegistry) }
        return try await server.replayStep(
            clientID: call.clientID, clientName: call.clientName, deviceID: call.deviceID,
            argumentsJSON: call.argumentsJSON, permitted: permitted)
    }
}

extension AgentToolRunner: RemoteAppInstaller {
    public func installUploadedApp(clientID: String, clientName: String, deviceID: String, file: URL) async throws {
        let server = try liveServer()
        if let fleetRegistry { try await Self.checkFleetDevice(deviceID, in: fleetRegistry) }
        do {
            try await server.installUploadedApp(
                clientID: clientID, clientName: clientName, deviceID: deviceID, file: file,
                timeout: RemoteToolLimits.installTimeout)
        } catch .refused(let message), .failed(let message) {
            throw RemoteToolRefusal(message)
        } catch .cancelled {
            throw CancellationError()
        }
    }
}

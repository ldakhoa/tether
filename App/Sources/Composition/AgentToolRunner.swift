import Foundation
import TetherAgent
import TetherCore
import TetherRemoteHost

/// The debugging tools a paired browser calls, run by the same core agents use: the core holds
/// the list and the arguments each tool may take, and records each call in the activity list under
/// the browser's name (`TetherAgentServer.callRemoteTool`). Uninstalling an app asks the person,
/// and so does installing one a browser uploaded (`TetherAgentServer.installUploadedApp`).
final class AgentToolRunner: RemoteAppLogRunner {
    private let server: TetherAgentServer
    private let fleetRegistry: DeviceRegistry?

    /// A little under the host's own limit, so the core stops a slow call and says which.
    static func coreLimit(for tool: String, asks: Bool) -> Duration {
        RemoteToolLimits.limit(for: tool, asks: asks) - .seconds(5)
    }

    init(server: TetherAgentServer, fleetRegistry: DeviceRegistry? = nil) {
        self.server = server
        self.fleetRegistry = fleetRegistry
    }

    static func checkFleetDevice(_ id: String, in registry: DeviceRegistry) async throws {
        let matches = await registry.devices().filter { $0.id.rawValue.caseInsensitiveCompare(id) == .orderedSame }
        guard id == id.trimmingCharacters(in: .whitespacesAndNewlines), matches.count == 1,
              let device = matches.first, device.id.rawValue == id, device.kind == .simulator || device.kind == .emulator else {
            throw RemoteToolRefusal("Only a simulator or emulator on this Mac can be used through the fleet.")
        }
    }

    func validateLogDevice(_ deviceID: String) async throws {
        guard let fleetRegistry else { throw CancellationError() }
        try await Self.checkFleetDevice(deviceID, in: fleetRegistry)
    }

    func tools() async -> [RemoteTool] {
        // Network tools are listed too; the host offers them only while the person allows it.
        server.remoteTools(networkCapture: true).map { RemoteTool(name: $0.name, title: $0.title) }
    }

    func hostTools() async -> Set<String> {
        Set(server.remoteTools().filter { !$0.takesDevice }.map(\.name))
    }

    func askingTools() async -> Set<String> {
        Set(server.remoteTools().filter(\.asksThePerson).map(\.name))
    }

    func call(_ call: RemoteToolCall) async throws -> RemoteToolOutput {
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
    func runningRecording(on deviceID: String) async throws -> URL? {
        await server.runningRecording(on: deviceID)
    }
}

extension AgentToolRunner: RemoteFlowRunner {
    func replay(_ call: RemoteToolCall, permitted: @escaping @Sendable () -> Bool) async throws -> String {
        if let fleetRegistry { try await Self.checkFleetDevice(call.deviceID, in: fleetRegistry) }
        return try await server.replayStep(
            clientID: call.clientID, clientName: call.clientName, deviceID: call.deviceID,
            argumentsJSON: call.argumentsJSON, permitted: permitted)
    }
}

extension AgentToolRunner: RemoteAppInstaller {
    func installUploadedApp(clientID: String, clientName: String, deviceID: String, file: URL) async throws {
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

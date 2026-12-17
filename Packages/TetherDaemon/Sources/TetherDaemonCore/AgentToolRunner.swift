import Foundation
import TetherAgent
import TetherRemoteHost

/// The debugging tools a paired browser calls, run by the same core agents use: the core holds
/// the list and the arguments each tool may take, and records each call in the activity list under
/// the browser's name (`TetherAgentServer.callRemoteTool`). Uninstalling an app asks the person,
/// and so does installing one a browser uploaded (`TetherAgentServer.installUploadedApp`).
@MainActor
final class AgentToolRunner: RemoteAppLogRunner {
    private let approvals: DaemonApprovals
    private weak var server: TetherAgentServer?

    /// A little under the host's own limit, so the core stops a slow call and says which.
    static func coreLimit(for tool: String, asks: Bool) -> Duration {
        RemoteToolLimits.limit(for: tool, asks: asks) - .seconds(5)
    }

    init(server: TetherAgentServer, approvals: DaemonApprovals) {
        self.approvals = approvals
        self.server = server
    }

    func validateLogDevice(_ deviceID: String) async throws {
        guard server != nil else { throw CancellationError() }
    }

    func tools() async -> [RemoteTool] {
        // Network tools are listed too; the host offers them only while the person allows it.
        // A browser cannot answer a prompt in the daemon terminal. Execution still
        // checks approval independently, including after a terminal disconnects.
        let attended = await approvals.interactive
        return (server?.remoteTools(networkCapture: true) ?? [])
            .filter { attended || !$0.asksThePerson }
            .map { RemoteTool(name: $0.name, title: $0.title) }
    }

    func hostTools() async -> Set<String> {
        Set((server?.remoteTools() ?? []).filter { !$0.takesDevice }.map(\.name))
    }

    func askingTools() async -> Set<String> {
        Set((server?.remoteTools() ?? []).filter(\.asksThePerson).map(\.name))
    }

    func call(_ call: RemoteToolCall) async throws -> RemoteToolOutput {
        guard let server else { throw CancellationError() }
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
        guard let server else { throw CancellationError() }
        return await server.runningRecording(on: deviceID)
    }
}

extension AgentToolRunner: RemoteFlowRunner {
    func replay(_ call: RemoteToolCall, permitted: @escaping @Sendable () -> Bool) async throws -> String {
        guard let server else { throw CancellationError() }
        return try await server.replayStep(
            clientID: call.clientID, clientName: call.clientName, deviceID: call.deviceID,
            argumentsJSON: call.argumentsJSON, permitted: permitted)
    }
}

extension AgentToolRunner: RemoteAppInstaller {
    func installUploadedApp(clientID: String, clientName: String, deviceID: String, file: URL) async throws {
        guard let server else { throw CancellationError() }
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

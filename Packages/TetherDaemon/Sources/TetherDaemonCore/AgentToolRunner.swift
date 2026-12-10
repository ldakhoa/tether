import Foundation
import TetherAgent
import TetherRemoteHost

/// The debugging tools a paired browser calls, run by the same core agents use: the core holds
/// the list and the arguments each tool may take, records each call in the activity list under
/// the browser's name, and never asks the person (`TetherAgentServer.callRemoteTool`).
@MainActor
final class AgentToolRunner: RemoteToolRunner {
    private weak var server: TetherAgentServer?

    /// A little under the host's own limit, so the core stops a slow call and says which.
    static let timeout: Duration = RemoteToolLimits.timeout - .seconds(5)

    init(server: TetherAgentServer) {
        self.server = server
    }

    func tools() async -> [RemoteTool] {
        // Network tools are listed too; the host offers them only while the person allows it.
        (server?.remoteTools(networkCapture: true) ?? []).map { RemoteTool(name: $0.name, title: $0.title) }
    }

    func hostTools() async -> Set<String> {
        Set((server?.remoteTools() ?? []).filter { !$0.takesDevice }.map(\.name))
    }

    func call(_ call: RemoteToolCall) async throws -> RemoteToolOutput {
        guard let server else { throw CancellationError() }
        do {
            let output = try await server.callRemoteTool(
                clientID: call.clientID, clientName: call.clientName, deviceID: call.deviceID, tool: call.tool,
                argumentsJSON: call.argumentsJSON, timeout: Self.timeout,
                networkCapture: call.allowsNetworkCapture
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

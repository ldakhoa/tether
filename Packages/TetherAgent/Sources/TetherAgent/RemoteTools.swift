import Foundation
internal import TetherCoreFFI

/// The tools a paired remote client (the browser page) may call, as the core lists them: a
/// short list that reads the screen, apps, logs and diagnostic reports, starts and quits apps,
/// and changes the device's reversible settings, and, with a second setting, captures network
/// traffic on simulators and emulators. Pairing authorizes the listed calls. The list and
/// the arguments each tool takes live in the core (`tether_core::tools::remote`).
public struct AgentRemoteTool: Hashable, Sendable {
    /// The name to call it by, e.g. `describe_ui`.
    public var name: String
    /// A short title for people, e.g. "Describe UI".
    public var title: String
    /// False for a tool that acts on the Mac rather than on a device (`create_simulator`): a call
    /// to it names no device.
    public var takesDevice: Bool

    public init(name: String, title: String, takesDevice: Bool = true) {
        self.name = name
        self.title = title
        self.takesDevice = takesDevice
    }
}

/// What a remote call produced. `isError`: the tool ran and reports a failure in `text`.
public struct AgentRemoteToolOutput: Hashable, Sendable {
    /// A picture a tool returned.
    public struct Image: Hashable, Sendable {
        public var mimeType: String
        public var data: Data

        public init(mimeType: String, data: Data) {
            self.mimeType = mimeType
            self.data = data
        }
    }

    public var text: String
    public var images: [Image]
    public var isError: Bool

    public init(text: String, images: [Image] = [], isError: Bool = false) {
        self.text = text
        self.images = images
        self.isError = isError
    }
}

/// Why a remote call did not run or did not finish.
public enum AgentRemoteToolError: LocalizedError, Hashable, Sendable {
    /// Not a tool, an argument or a device a remote client may use.
    case refused(String)
    /// The tool ran and failed, or took too long.
    case failed(String)
    case cancelled

    public var errorDescription: String? {
        switch self {
        case .refused(let message), .failed(let message): message
        case .cancelled: "Cancelled."
        }
    }
}

/// A tool that needs Tether.app, so the standalone daemon turns it down.
public struct AgentToolNeedingApp: Sendable, Equatable {
    public var name: String
    /// The daemon lists it and refuses a call; false when `tools/list` leaves it out.
    public var isListed: Bool
    public var reason: String
}

extension TetherAgentServer {
    /// Every tool name the core knows, whether or not a remote client may call it. For tests
    /// that check a list of names against the real catalog.
    public static var allToolNames: [String] { ffiToolNames() }

    /// The tools that do not work without Tether.app, each with why.
    public static var toolsNeedingApp: [AgentToolNeedingApp] {
        ffiToolsNeedingApp().map {
            AgentToolNeedingApp(name: $0.name, isListed: $0.listed, reason: $0.reason)
        }
    }

    /// The tools a remote client may call on this server's devices. `networkCapture` adds the
    /// `network_*` tools a browser may use; pass the person's Allow Network Capture in the
    /// Browser setting, which is off by default because captured traffic shows credentials.
    public func remoteTools(networkCapture: Bool = false) -> [AgentRemoteTool] {
        core.remoteTools(networkCapture: networkCapture).map {
            AgentRemoteTool(name: $0.name, title: $0.title, takesDevice: $0.takesDevice)
        }
    }

    /// Runs one remote call on a device (`deviceID` empty for a tool that takes none), recorded in
    /// the activity list under `clientName`. Runs whether or not the agent socket is listening.
    /// Cancelling the task cancels the call.
    public func callRemoteTool(
        clientID: String,
        clientName: String,
        deviceID: String,
        tool: String,
        argumentsJSON: String,
        timeout: Duration,
        networkCapture: Bool = false
    ) async throws(AgentRemoteToolError) -> AgentRemoteToolOutput {
        do {
            let output = try await core.callRemoteTool(
                clientId: clientID, clientName: clientName, deviceId: deviceID, tool: tool,
                argumentsJson: argumentsJSON, timeout: timeout.timeInterval,
                networkCapture: networkCapture
            )
            return AgentRemoteToolOutput(
                text: output.text,
                images: output.images.map { AgentRemoteToolOutput.Image(mimeType: $0.mimeType, data: $0.data) },
                isError: output.isError
            )
        } catch let error as FfiRemoteToolError {
            switch error {
            case .Refused(let message): throw .refused(message)
            case .Failed(let message): throw .failed(message)
            case .Cancelled: throw .cancelled
            }
        } catch {
            throw .failed(error.localizedDescription)
        }
    }
}

import Foundation
internal import TetherCoreFFI

private final class ReplayAccess: FfiReplayAccess {
    let check: @Sendable () -> Bool

    init(_ check: @escaping @Sendable () -> Bool) { self.check = check }

    func permitted() -> Bool { check() }
}

/// The tools a paired remote client (the browser page) may call, as the core lists them: a
/// short list that reads the screen, apps, logs and diagnostic reports, starts and quits apps,
/// and changes the device's reversible settings, and, with a second setting, captures network
/// traffic on simulators and emulators. Pairing authorizes the listed calls, except the few that
/// still ask the person at the host (`asksThePerson`). The list and the arguments each tool takes
/// live in the core (`tether_core::tools::remote`).
public struct AgentRemoteTool: Hashable, Sendable {
    /// The name to call it by, e.g. `describe_ui`.
    public var name: String
    /// A short title for people, e.g. "Describe UI".
    public var title: String
    /// False for a tool that acts on the Mac rather than on a device (`create_simulator`): a call
    /// to it names no device.
    public var takesDevice: Bool
    /// Whether a call is put to the person at the host (`uninstall_app`), so it may wait for them.
    public var asksThePerson: Bool

    public init(name: String, title: String, takesDevice: Bool = true, asksThePerson: Bool = false) {
        self.name = name
        self.title = title
        self.takesDevice = takesDevice
        self.asksThePerson = asksThePerson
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
    /// The capture this call created, or observed with network_status. Stays on the Mac for cleanup.
    public var captureID: UInt64?

    public init(text: String, images: [Image] = [], isError: Bool = false, captureID: UInt64? = nil) {
        self.text = text
        self.images = images
        self.isError = isError
        self.captureID = captureID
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

extension AgentRemoteToolError {
    /// What the core's `error` means to a remote client.
    fileprivate init(_ error: any Error) {
        switch error as? FfiRemoteToolError {
        case .Refused(let message): self = .refused(message)
        case .Failed(let message): self = .failed(message)
        case .Cancelled: self = .cancelled
        case nil: self = .failed(error.localizedDescription)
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

    public func replayStep(
        clientID: String, clientName: String, deviceID: String, argumentsJSON: String,
        permitted: @escaping @Sendable () -> Bool
    ) async throws(AgentRemoteToolError) -> String {
        guard !Task.isCancelled, permitted() else { throw .cancelled }
        let output = try await answer(to: core.replayStep(
            clientId: clientID, clientName: clientName, deviceId: deviceID, argumentsJson: argumentsJSON,
            access: ReplayAccess(permitted)))
        return output.text
    }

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
            AgentRemoteTool(
                name: $0.name, title: $0.title, takesDevice: $0.takesDevice,
                asksThePerson: $0.asksThePerson)
        }
    }

    /// Runs one remote call on a device (`deviceID` empty for a tool that takes none), recorded in
    /// the activity list under `clientName`. Runs whether or not the agent socket is listening.
    ///
    /// Cancelling the task withdraws the call: one still waiting, for the person
    /// (`AgentRemoteTool.asksThePerson`) or for its turn, never runs, and one that has started
    /// stops where the tool checks for cancellation, or finishes. This returns once the core is
    /// done with the call.
    ///
    /// With `sessionSince`, only network requests, logs and reports dated
    /// after that time are visible. The host passes the start of the session to exclude what
    /// the session before theirs recorded.
    public func callRemoteTool(
        clientID: String,
        clientName: String,
        deviceID: String,
        tool: String,
        argumentsJSON: String,
        timeout: Duration,
        networkCapture: Bool = false,
        sessionSince: Date? = nil,
        reportStart: (@Sendable (URL?, UInt64?) -> Void)? = nil,
        reportSkippedChange: (@Sendable () -> Void)? = nil
    ) async throws(AgentRemoteToolError) -> AgentRemoteToolOutput {
        guard !Task.isCancelled else {
            reportSkippedChange?()
            if tool == "start_recording" || tool == "network_start" { reportStart?(nil, nil) }
            throw .cancelled
        }
        let call = core.callRemoteTool(
            clientId: clientID, clientName: clientName, deviceId: deviceID, tool: tool,
            argumentsJson: argumentsJSON, timeout: timeout.timeInterval, networkCapture: networkCapture,
            sessionSince: sessionSince)
        defer {
            if let reportSkippedChange, !call.dispatched() { reportSkippedChange() }
            if tool == "start_recording" || tool == "network_start" {
                reportStart?(call.startedRecording().map { URL(filePath: $0) }, call.captureId())
            }
        }
        let output = try await answer(to: call)
        return AgentRemoteToolOutput(
            text: output.text,
            images: output.images.map { AgentRemoteToolOutput.Image(mimeType: $0.mimeType, data: $0.data) },
            isError: output.isError,
            captureID: output.captureId
        )
    }

    /// Waits for a call, telling the core when the task is cancelled: cancelling a task does not
    /// reach it on its own.
    private func answer(to call: FfiRemoteCall) async throws(AgentRemoteToolError) -> FfiRemoteToolOutput {
        do {
            return try await withTaskCancellationHandler {
                try await call.result()
            } onCancel: {
                call.cancel()
            }
        } catch {
            throw AgentRemoteToolError(error)
        }
    }

    /// Installs the app file a paired browser uploaded, after asking the person as for an agent's
    /// `install_app`: pairing a browser is not consent to install. Cancelling the task withdraws
    /// the question; an install that has already started finishes, and this returns as it did.
    public func installUploadedApp(
        clientID: String,
        clientName: String,
        deviceID: String,
        file: URL,
        timeout: Duration
    ) async throws(AgentRemoteToolError) {
        let output = try await answer(
            to: core.installUploadedApp(
                clientId: clientID, clientName: clientName, deviceId: deviceID, stagedPath: file.path,
                timeout: timeout.timeInterval))
        if output.isError { throw .failed(output.text) }
    }
}

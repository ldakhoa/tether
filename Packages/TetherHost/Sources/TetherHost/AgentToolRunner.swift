import Foundation
import TetherAgent
import TetherCore
import TetherRemoteHost

/// A paired page can ask the local person to unlock one phone. It cannot supply
/// prompt text, a passcode, an Automation mode or another target in the arguments.
public struct BrowserUnlock: Sendable {
    static let tool = "request_unlock"
    private let registry: DeviceRegistry
    private let person: any HandoffProvider

    public init(registry: DeviceRegistry, person: any HandoffProvider) {
        self.registry = registry
        self.person = person
    }

    func call(_ call: RemoteToolCall) async throws -> RemoteToolOutput {
        guard call.argumentsJSON.wholeMatch(of: /[ \t\r\n]*\{[ \t\r\n]*\}[ \t\r\n]*/) != nil,
              !call.deviceID.isEmpty, let device = await registry.devices().first(where: { $0.id.rawValue == call.deviceID }),
              device.kind == .physical, device.isBooted, device.platform == .iOS || device.platform == .iPadOS
        else { throw RemoteToolRefusal("Choose a connected iPhone or iPad to request an unlock.") }
        try Task.checkCancellation()
        let outcome = await person.requestUser(HandoffRequest(
            client: AgentClient(name: "Paired browser"), deviceID: device.id, reason: .deviceLocked,
            message: "Please unlock this device for the paired browser."
        ))
        switch outcome {
        case .done: return RemoteToolOutput(text: "Handoff completed. Check the device screen.")
        case .declined: throw RemoteToolRefusal("The person declined the unlock request.")
        case .cancelled: throw RemoteToolRefusal("The unlock request ended without an answer.")
        }
    }
}

/// Runs browser tools, replay steps and uploads through the host's agent server. The
/// server checks each call again and records it under the browser's name.
public final class AgentToolRunner: RemoteAppLogRunner {
    private let server: @Sendable () -> TetherAgentServer?
    private let unlock: BrowserUnlock?
    private let fleetRegistry: DeviceRegistry?
    private let isAttended: @Sendable () async -> Bool
    private let validateLog: @Sendable (String) async throws -> Void

    /// A little under the host's own limit, so the core stops a slow call and says which.
    private static func coreLimit(for call: RemoteToolCall, asks: Bool) -> Duration {
        (call.limit ?? RemoteToolLimits.limit(for: call.tool, asks: asks)) - .seconds(5)
    }

    /// The runner for Tether.app, which keeps `server` alive. With `fleetRegistry`, every call
    /// that names a device must name a simulator or emulator in it, and app logs are followed only
    /// then.
    public init(server: TetherAgentServer, fleetRegistry: DeviceRegistry? = nil, unlock: BrowserUnlock? = nil) {
        self.unlock = fleetRegistry == nil ? unlock : nil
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
    public init(server: TetherAgentServer, isAttended: @escaping @Sendable () async -> Bool, unlock: BrowserUnlock? = nil) {
        self.unlock = unlock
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
        var tools = (server()?.remoteTools(networkCapture: true) ?? [])
            .filter { attended || !$0.asksThePerson }
            .map { RemoteTool(name: $0.name, title: $0.title) }
        if attended, unlock != nil, server() != nil {
            tools.append(RemoteTool(name: BrowserUnlock.tool, title: "Request Unlock"))
        }
        return tools
    }

    public func hostTools() async -> Set<String> {
        Set((server()?.remoteTools() ?? []).filter { !$0.takesDevice }.map(\.name))
    }

    public func askingTools() async -> Set<String> {
        var names = Set((server()?.remoteTools() ?? []).filter(\.asksThePerson).map(\.name))
        if unlock != nil { names.insert(BrowserUnlock.tool) }
        return names
    }

    public func call(_ call: RemoteToolCall) async throws -> RemoteToolOutput {
        if call.tool == "start_recording" || call.tool == "network_start" {
            // A refusal before dispatch leaves nothing for the session to stop.
            call.startReceipt?.confirm(movie: nil, captureID: nil)
        }
        let server: TetherAgentServer
        do {
            server = try liveServer()
            if let fleetRegistry, !call.deviceID.isEmpty {
                try await Self.checkFleetDevice(call.deviceID, in: fleetRegistry)
            }
        } catch {
            call.networkChange?.confirmNotDispatched()
            throw error
        }
        if call.tool == BrowserUnlock.tool {
            guard let unlock, await isAttended() else { throw RemoteToolRefusal("Nobody is available to unlock this device.") }
            return try await unlock.call(call)
        }
        if let movie = call.recordingCleanup {
            guard call.tool == "stop_recording", !call.deviceID.isEmpty, call.networkCleanup == nil else {
                throw RemoteToolRefusal("Invalid recording cleanup.")
            }
            try await server.stopRecording(on: call.deviceID, writing: movie)
            return RemoteToolOutput(text: "Checked the session recording.")
        }
        if let cleanup = call.networkCleanup {
            guard call.tool == "network_stop", call.allowsNetworkCapture, !call.deviceID.isEmpty else {
                throw RemoteToolRefusal("Invalid network cleanup.")
            }
            switch cleanup {
            case .routeReset:
                try await server.retryPendingRouteReset(on: call.deviceID)
            case .capture(let captureID):
                guard let captureID else { throw RemoteToolRefusal("Could not identify the browser's network capture.") }
                try await server.stopCapture(on: call.deviceID, captureID: captureID)
            }
            return RemoteToolOutput(text: "Checked the device's proxy settings.")
        }
        do {
            let output = try await server.callRemoteTool(
                clientID: call.clientID, clientName: call.clientName, deviceID: call.deviceID, tool: call.tool,
                argumentsJSON: call.argumentsJSON,
                timeout: Self.coreLimit(for: call, asks: await askingTools().contains(call.tool)),
                networkCapture: call.allowsNetworkCapture, sessionSince: call.sessionSince,
                reportStart: { movie, captureID in
                    call.startReceipt?.confirm(movie: movie, captureID: captureID)
                },
                reportSkippedChange: call.networkChange.map { receipt in
                    { @Sendable in receipt.confirmNotDispatched() }
                }
            )
            return RemoteToolOutput(
                text: output.text,
                images: output.images.map { RemoteToolImage(mimeType: $0.mimeType, data: $0.data) },
                isError: output.isError, captureID: output.captureID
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

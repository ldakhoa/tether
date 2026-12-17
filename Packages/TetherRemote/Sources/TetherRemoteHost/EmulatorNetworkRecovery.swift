#if os(macOS)
import Foundation
import TetherCore

struct EmulatorNetworkRecovery: Sendable {
    private struct Settings: Decodable {
        struct Values: Decodable {
            let airplane_mode: Airplane?
        }

        struct Airplane: Decodable {
            let supported: Bool
            let value: Bool?
        }

        let settings: Values
        let readError: String?
    }

    private let call: RemoteToolCall
    private let connection: UUID
    private let access: SessionAccessGrant
    private let permission: SessionAccessGrant
    private let backend: String
    private let registry: DeviceRegistry
    private let server: RemoteControlServer
    private let runner: any RemoteToolRunner

    static func prepare(_ call: RemoteToolCall, connection: UUID, server: RemoteControlServer,
                        registry: DeviceRegistry) async -> Self? {
        guard RemoteToolLimits.bootingTools.contains(call.tool) || call.tool == "flow_step",
              let sessions = server.deviceSessions, let permission = server.replayAccess,
              let runner = server.browserToolRunner, sessions.deviceScope(call.deviceID) == .full,
              let access = await sessions.currentAccess(connection, call.deviceID),
              let device = await registry.devices().first(where: { $0.id.rawValue == call.deviceID }),
              device.kind == .emulator, device.platform == .android,
              device.state == (call.tool == "boot_device" ? .shutdown : .booted) else { return nil }
        return Self(call: call, connection: connection, access: access, permission: permission,
                    backend: device.backendID, registry: registry, server: server, runner: runner)
    }

    func restore() async throws {
        do {
            try await withTimeout(.seconds(8), what: "Emulator network check") {
                guard await runner.allowsReplaySettings(), let offline = try await airplaneMode() else {
                    if call.tool == "flow_step" { throw RemoteToolRefusal("Airplane mode unavailable.") }
                    return
                }
                guard offline else { return }
                try await perform("set_device_setting", #"{"setting":"airplane_mode","value":false}"#)
                guard try await airplaneMode() == false else { throw RemoteToolRefusal("Airplane mode did not turn off.") }
            }
        } catch is CancellationError {
            throw CancellationError()
        } catch {
            if call.tool == "flow_step" {
                throw RemoteToolRefusal("Replay needs confirmation that airplane mode is off.")
            }
            throw RemoteToolRefusal("The emulator started, but the Mac couldn't confirm that airplane mode is off. Check the network button.")
        }
    }

    private func airplaneMode() async throws -> Bool? {
        let output = try await perform("get_device_settings", #"{"format":"json"}"#)
        let reply = try JSONDecoder().decode(Settings.self, from: Data(output.utf8))
        guard let setting = reply.settings.airplane_mode, setting.supported else { return nil }
        guard reply.readError?.isEmpty != false, let enabled = setting.value else {
            throw RemoteToolRefusal("Cannot read airplane mode.")
        }
        return enabled
    }

    @discardableResult
    private func perform(_ tool: String, _ arguments: String) async throws -> String {
        guard let sessions = server.deviceSessions,
              let device = await registry.devices().first(where: { $0.id.rawValue == call.deviceID }),
              device.kind == .emulator, device.platform == .android, device.backendID == backend, device.state == .booted,
              await sessions.currentAccess(connection, call.deviceID) === access, sessions.deviceScope(call.deviceID) == .full,
              !Task.isCancelled, permission.isValid, access.isValid else { throw CancellationError() }
        var request = call
        request.tool = tool
        request.argumentsJSON = arguments
        let output = try await server.runBrowserTool(request, session: connection, on: runner)
        guard !Task.isCancelled, permission.isValid, access.isValid,
              await sessions.currentAccess(connection, call.deviceID) === access else { throw CancellationError() }
        guard !output.isError else { throw RemoteToolRefusal("Network setting unavailable.") }
        return output.text
    }
}
#endif

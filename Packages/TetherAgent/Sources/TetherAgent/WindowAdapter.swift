import Foundation
public import TetherCore
internal import TetherCoreFFI

/// What an agent asks Tether's window to do with one device: `select_device`, the mirroring
/// tools, `remove_device_from_list` and `unpair_device`.
public enum AgentWindowAction: String, CaseIterable, Sendable {
    /// Select the device in the sidebar, as clicking it does.
    case selectDevice
    /// Start the device's mirror, as Start Mirroring does.
    case startMirroring
    /// Stop the device's mirror, as Stop Mirroring does. The device keeps running.
    case stopMirroring
    /// Drop the mirror's connection and open a fresh one, as Reconnect does.
    case reconnectMirroring
    /// Leave the device out of the list, as Remove from List does. It is not deleted.
    case removeFromList
    /// Make this Mac stop trusting a real iPhone or iPad, as Unpair… does. The person has been
    /// asked first; the device's mirror and session are closed before it is unpaired.
    case unpairDevice
}

/// Why the window could not do what an agent asked, as a sentence the agent reads.
public struct AgentWindowRefusal: LocalizedError, Equatable, Sendable {
    public var message: String
    public init(_ message: String) { self.message = message }
    public var errorDescription: String? { message }
}

/// The app's window, for the tools that change what it shows. The core has already checked what
/// it can (a mirror needs a running device; real devices stay in the list), so an implementation
/// does the action on its own models and says what happened in a sentence, including when no
/// window shows the device. Throw `AgentWindowRefusal` (or any error) to refuse.
public protocol AgentWindowControl: AnyObject, Sendable {
    @MainActor func perform(_ action: AgentWindowAction, on device: DeviceID) async throws -> String
}

/// `AgentWindowControl` as the core's window host.
final class WindowAdapter: FfiWindowHost {
    private let control: any AgentWindowControl

    init(_ control: any AgentWindowControl) {
        self.control = control
    }

    func perform(request: FfiWindowRequest) async throws -> FfiWindowReply {
        let action = AgentWindowAction(request.action)
        do {
            let message = try await control.perform(action, on: DeviceID(request.deviceId))
            return FfiWindowReply(message: message)
        } catch {
            throw FfiWindowError.Refused(message: error.localizedDescription)
        }
    }
}

extension AgentWindowAction {
    init(_ action: FfiWindowAction) {
        switch action {
        case .selectDevice: self = .selectDevice
        case .startMirroring: self = .startMirroring
        case .stopMirroring: self = .stopMirroring
        case .reconnectMirroring: self = .reconnectMirroring
        case .removeFromList: self = .removeFromList
        case .unpairDevice: self = .unpairDevice
        }
    }
}

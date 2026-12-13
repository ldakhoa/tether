internal import TetherCoreFFI

/// One person per device, as agents meet it. The program serving remote control implements this
/// over its device sessions when it keeps them; every agent connection to this server is one
/// holder, "an agent", and its calls on a device ask here first. With it, `release_device` is
/// offered and the server's instructions tell agents how sessions work.
public protocol AgentDeviceHolds: Sendable {
    /// An agent's call on the device with `deviceID`: takes it for the agents when it is free and
    /// keeps their session going. Returns the sentence the agent is refused with when a person
    /// holds the device or is coming back to it, naming no more than a browser would see.
    func agentCall(deviceID: String) async -> String?

    /// The agents are done with the device: ends their session at once. Returns whether they held
    /// it.
    func release(deviceID: String) async -> Bool
}

/// `AgentDeviceHolds` as the core's device holds.
final class DeviceHoldsAdapter: FfiDeviceHolds {
    private let holds: any AgentDeviceHolds

    init(_ holds: any AgentDeviceHolds) {
        self.holds = holds
    }

    func agentCall(deviceId: String) async -> String? {
        await holds.agentCall(deviceID: deviceId)
    }

    func release(deviceId: String) async -> Bool {
        await holds.release(deviceID: deviceId)
    }
}

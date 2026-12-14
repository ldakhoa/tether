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

    /// An agent is about to start the device with `deviceID` (boot it, or restart or erase it):
    /// waits for the Mac's turn, one device starting at a time. Returns `.go` with a sentence on
    /// how long it waited, if it did, or `.refused` with why nothing may start. Every `.go` is
    /// followed by `endStart(deviceID:)`.
    func beginStart(deviceID: String) async -> AgentStartAnswer

    /// The start of the device is over, done or failed.
    func endStart(deviceID: String) async
}

/// Whether an agent may start a device now.
public enum AgentStartAnswer: Sendable, Equatable {
    /// It may; `note`, when there is one, says how long it waited, for the agent's answer.
    case go(note: String?)
    /// It may not, for the reason given.
    case refused(String)
}

extension AgentDeviceHolds {
    /// Starts are not taken in turn: every start goes at once.
    public func beginStart(deviceID: String) async -> AgentStartAnswer { .go(note: nil) }

    public func endStart(deviceID: String) async {}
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

    func beginStart(deviceId: String) async -> FfiStartAnswer {
        switch await holds.beginStart(deviceID: deviceId) {
        case .go(let note): .go(note: note)
        case .refused(let sentence): .refused(sentence: sentence)
        }
    }

    func endStart(deviceId: String) async {
        await holds.endStart(deviceID: deviceId)
    }
}

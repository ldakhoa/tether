import Foundation

extension DeviceSessions {
    /// An agent's tool call on a device, as the agent reads it: nil when the call may go ahead
    /// (the device was free or already the agents'), or the sentence it is refused with. The
    /// sentence names the person as a browser would, and the agent is never offered a takeover.
    public func agentRefusal(_ deviceID: String, agent: SessionHolder = .anAgent) -> String? {
        guard let refusal = agentCall(deviceID, agent: agent) else { return nil }
        return SessionWording.refusal(refusal, deviceName: deviceName(deviceID), canTakeOver: false, now: clock.now)
    }
}

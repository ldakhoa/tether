import Foundation

public enum FleetAgentAccess: Sendable, Equatable {
    case granted
    case refused(String)
    case load
    case anotherStarting
    case lowMemory
    case capacity
    /// One of the Mac's own limits on what runs has no place left.
    case limit(StartWaitReason)
}

extension DeviceSessions {
    public func claimAgent(
        _ deviceID: String, owner: String, current: @Sendable () -> Bool = { true }
    ) -> FleetAgentAccess {
        guard current() else { return .refused("Fleet agent access ended.") }
        guard let refusal = agentCall(deviceID, agent: .agent(name: owner), current: current) else {
            holds[deviceID]?.leased = true
            return .granted
        }
        if case .macBusy = refusal { return .load }
        return .refused(SessionWording.refusal(refusal, deviceName: deviceName(deviceID), canTakeOver: false, now: clock.now))
    }

    /// A link may lose agent permission while waiting for this actor.
    public func renewAgent(_ deviceID: String, owner: String, current: @Sendable () -> Bool = { true }) -> String? {
        guard current() else { return "Fleet agent access ended." }
        let agent = SessionHolder.agent(name: owner)
        guard holds[deviceID]?.holder == agent else { return "This agent no longer holds the device." }
        guard let refusal = agentCall(deviceID, agent: agent, current: current) else { return nil }
        return SessionWording.refusal(refusal, deviceName: deviceName(deviceID), canTakeOver: false, now: clock.now)
    }

    /// An agent's tool call on a device, as the agent reads it: nil when the call may go ahead
    /// (the device was free or already the agents'), or the sentence it is refused with. The
    /// sentence names the person as a browser would, and the agent is never offered a takeover.
    public func agentRefusal(_ deviceID: String, agent: SessionHolder = .anAgent) -> String? {
        guard let refusal = agentCall(deviceID, agent: agent) else { return nil }
        return SessionWording.refusal(refusal, deviceName: deviceName(deviceID), canTakeOver: false, now: clock.now)
    }
}

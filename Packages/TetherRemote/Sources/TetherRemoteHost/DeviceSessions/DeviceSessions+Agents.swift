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

/// Whether a disposable worker's device stays on after its hold, so that it can be saved.
public enum KeptForSaving: Sendable, Equatable {
    case kept
    /// The hold does not stand, or the device does not run or is just being started.
    case notRunning
    /// The device is as before: the start of the save could not be recorded.
    case notRecorded
}

extension DeviceSessions {
    /// Keeps the device `owner` holds on when the hold ends, also one the hold started: its files
    /// are saved once it is shut down in order. Only for a worker whose device goes away with its
    /// one hold, so nobody else ever gets the device. `record` writes down that the save began;
    /// when it returns false nothing changes.
    public func keepForSaving(_ deviceID: String, owner: String, record: @Sendable () -> Bool) -> KeptForSaving {
        guard fleetSingleUse, let hold = holds[deviceID], hold.holder == .agent(name: owner), !hold.isExpired(at: clock.now),
              hold.accessGrant.isValid, !hold.deviceStopped, hold.bootMarker == nil, activeStarts[deviceID] == nil,
              let device = devices[deviceID], device.isRunning, !device.isReal else { return .notRunning }
        guard record() else { return .notRecorded }
        holds[deviceID]?.startedDevice = false
        holds[deviceID]?.offWhenTaken = false
        return .kept
    }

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

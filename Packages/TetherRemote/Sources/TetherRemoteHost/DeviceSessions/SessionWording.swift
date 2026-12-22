import Foundation

/// The sentences a refused holder reads: an older client in its error and refusal messages, a
/// page in a reply it did not expect, an agent in a tool failure. They name no more than a browser
/// is shown: a person by the name everyone sees, an agent never by name.
public enum SessionWording {
    /// Why `refusal` keeps the asker from a device called `deviceName`. `canTakeOver` is for a
    /// client that offers Take Over and Take Control (protocol version 14).
    public static func refusal(_ refusal: SessionRefusal, deviceName: String, canTakeOver: Bool, now: Date) -> String {
        switch refusal {
        case .held(let state), .holderPresent(let state):
            return heldSentence(state, deviceName: deviceName, now: now) + " Try again later, or use another device."
        case .agentDriving:
            return canTakeOver
                ? "An agent is driving \(deviceName). You can watch it, or choose Take Control to use it yourself."
                : "An agent is driving \(deviceName). Try again later, or use another device."
        case .shuttingDown:
            return "\(deviceName) is shutting down after the previous session. Try again shortly."
        case .workerUnavailable:
            return "The Mac could not confirm this worker is ready. Check its device, free disk space and memory, or try another device."
        case .shutdownFailed:
            return "The Mac could not shut down \(deviceName). Ask its operator to check the device before restarting remote access."
        case .cleaningUp:
            return "\(deviceName) is being cleaned up after the previous session. Try again shortly."
        case .cleanupFailed:
            return "The Mac could not finish cleaning up \(deviceName) after the previous session. "
                + "It waits for active stops and retries failed ones. Try again later or ask the operator to check the device."
        case .notHeld:
            return "You have no session on \(deviceName)."
        case .deviceStopped:
            return deviceStopped
        case .macBusy(let overload):
            return busy(overload)
        }
    }

    /// As the core says it to a fleet agent: see `deviceStoppedSentence()` there.
    public static let deviceStopped = "The device stopped by itself during the hold, so this step did not run or did not finish. "
        + "The hold has ended. Take a device again before you go on."

    /// Why the Mac hands out no free device now: "This Mac is too busy to take another device
    /// now: its processor is over 80% in use. Try again later, or pick another Mac."
    public static func busy(_ overload: SessionOverload) -> String {
        let what = switch (overload.cpu, overload.memory) {
        case (true, true): "its processor and memory are over \(overload.limit)% in use"
        case (true, false): "its processor is over \(overload.limit)% in use"
        default: "over \(overload.limit)% of its memory is in use"
        }
        return "This Mac is too busy to take another device now: \(what). Try again later, or pick another Mac."
    }

    /// What a person waiting to start a device is shown while it waits.
    public static func startWait(_ reason: StartWaitReason) -> String {
        switch reason {
        case .anotherStarting: "Another device is starting on this Mac; yours is next."
        case .lowMemory: "This Mac is short of memory; your device starts as soon as some is free, within a minute."
        case .iosLimit: "This Mac runs as many simulators as it allows; yours starts if one stops within a minute."
        case .androidLimit: "This Mac runs as many Android emulators as it allows; yours starts if one stops within a minute."
        case .runningLimit: "This Mac runs as many simulators and emulators as it allows; yours starts if one stops within a minute."
        case .memoryBudget: "What runs on this Mac leaves too little of its memory; your device starts if one stops within a minute."
        }
    }

    /// What an agent's answer says after its start waited `seconds`.
    static func startWaited(_ seconds: TimeInterval, _ reason: StartWaitReason) -> String {
        let count = max(1, Int(seconds.rounded()))
        let time = count == 1 ? "1 second" : "\(count) seconds"
        return switch reason {
        case .anotherStarting: "It waited \(time) for another device on this Mac to start first."
        case .lowMemory: "It waited \(time) for this Mac to free some memory."
        case .iosLimit, .androidLimit, .runningLimit, .memoryBudget: "It waited \(time) for another device on this Mac to stop."
        }
    }

    /// Why an agent's start was not made after it waited as long as an agent's start may.
    static func startGaveUp(_ reason: StartWaitReason) -> String {
        switch reason {
        case .anotherStarting:
            "Another device is still starting on this Mac, and only one starts at a time. Nothing was started. Try again in about 30 seconds."
        case .lowMemory:
            "This Mac is critically short of memory, so it starts no device now. Nothing was started. Try again in about 30 seconds, or use another Mac."
        case .iosLimit, .androidLimit, .runningLimit, .memoryBudget: startLimit(reason)
        }
    }

    /// The same sentence the device registry refuses a start with, reason first (`StartLimit`).
    private static func startLimit(_ reason: StartWaitReason) -> String {
        let what = switch reason {
        case .iosLimit: "This Mac already runs as many simulators as it allows."
        case .androidLimit: "This Mac already runs as many Android emulators as it allows."
        case .memoryBudget: "What runs on this Mac leaves too little of its memory for this device."
        default: "This Mac already runs as many simulators and emulators as it allows."
        }
        return "\(reason.rawValue): \(what) Nothing was started. Try again when a device has stopped."
    }

    /// Active Fleet leases and devices that cannot be safely reclaimed still count.
    /// `weight` is what the kept devices count for, `adding` what the new one would, both in
    /// quarters of a device.
    static func agentCap(devices: Int, weight: Int, adding: Int, cap: Int, note: String) -> String {
        let kept = devices == 1 ? "1 device" : "\(devices) devices"
        let counted = weight == devices * 4 && adding == 4 ? "" : " (\(note))"
        return "agent_limit: Agents already keep \(kept) started on this Mac, and it allows them \(cap)\(counted). "
            + "Too few idle devices can be released safely. Call release_device on one you are done with, then try again."
    }

    /// Who has the device, in a sentence: "Test iPhone is in use by Ana."
    static func heldSentence(_ state: DeviceSessionState, deviceName: String, now: Date) -> String {
        switch state.holder {
        case .agent:
            return "An agent is using \(deviceName)."
        case .person(let person):
            guard let until = state.waitingUntil else { return "\(deviceName) is in use by \(person.name)." }
            return "\(deviceName) is kept for \(person.name), who may come back within \(minutes(until.timeIntervalSince(now)))."
        }
    }

    /// "1 minute", "4 minutes": rounded up, so a session about to end never reads "0 minutes".
    static func minutes(_ seconds: TimeInterval) -> String {
        let count = max(1, Int((seconds / 60).rounded(.up)))
        return count == 1 ? "1 minute" : "\(count) minutes"
    }
}

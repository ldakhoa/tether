import Foundation

/// The sentences a refused holder reads: an older client in its error and refusal messages, a
/// page in a reply it did not expect, an agent in a tool failure. They name no more than a browser
/// is shown: a person by the name everyone sees, an agent never by name.
public enum SessionWording {
    /// Why `refusal` keeps the asker from a device called `deviceName`. `canTakeOver` is for a
    /// client that offers Take Over and Take Control (protocol version 10).
    public static func refusal(_ refusal: SessionRefusal, deviceName: String, canTakeOver: Bool, now: Date) -> String {
        switch refusal {
        case .held(let state), .holderPresent(let state):
            return heldSentence(state, deviceName: deviceName, now: now) + " Try again later, or use another device."
        case .agentDriving:
            return canTakeOver
                ? "An agent is driving \(deviceName). You can watch it, or choose Take Control to use it yourself."
                : "An agent is driving \(deviceName). Try again later, or use another device."
        case .notHeld:
            return "You have no session on \(deviceName)."
        }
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

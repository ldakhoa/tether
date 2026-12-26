import Darwin
import Foundation
import TetherCore

/// Answers a request for a device's passcode at the terminal of `tether serve`. The passcode is typed
/// at a hidden prompt there, never as part of a command or of the request.
struct TerminalUnlock: Sendable {
    enum Action: String, Sendable {
        case remember, touchid, forget
        case rememberWithoutTouchID = "remember without touchid"
        case unlock, enter
    }
    let provider: any DeviceUnlockProvider
    let output: DaemonOutput
    var readCode: @Sendable () -> Passcode? = Self.readHiddenCode

    /// True once the device is unlocked, or its prompt took the passcode. Throws when Tether cannot
    /// type on it.
    func run(_ action: Action, on id: DeviceID) async throws -> Bool {
        try Task.checkCancellation()
        if action == .forget {
            do {
                try await provider.forgetPasscode(of: id)
                output.emit("handoff", "Forgot the saved passcode. The request is still waiting.")
            } catch let error as DeviceUnlockError {
                output.emit("handoff", error.message)
            }
            return false
        }
        let status = await provider.unlockStatus(of: id, fresh: false)
        guard status.canUnlock else { throw CancellationError() }
        if let help = help(for: action, status: status) {
            output.emit("handoff", help)
            return false
        }
        let outcome: DeviceUnlockOutcome
        switch action {
        case .touchid, .unlock:
            outcome = await provider.useSavedPasscode(on: id, for: nil, allowingWithoutTouchID: { true })
        case .enter, .remember, .rememberWithoutTouchID:
            guard let code = readCode() else {
                output.emit("handoff", "Enter the passcode at the hidden prompt: letters, digits and symbols of a US keyboard. Nothing was sent.")
                return false
            }
            try Task.checkCancellation()
            let memory: PasscodeMemory = switch action {
            case .remember: .touchID
            case .rememberWithoutTouchID: .withoutTouchID
            default: .no
            }
            outcome = await provider.enterPasscode(code, on: id, remembering: memory)
        case .forget: return false
        }
        switch outcome {
        case .unlocked: return true
        case .unlockedNotSaved:
            output.emit("handoff", "The device took the passcode, but it was not saved.")
            return true
        case .stillLocked: output.emit("handoff", "Still locked. Check the device before trying again.")
        case .cancelled: output.emit("handoff", "Touch ID was cancelled. The request is still waiting.")
        case .failed(let message): output.emit("handoff", message)
        }
        return false
    }

    /// What to type instead, when `action` does not fit what is saved.
    private func help(for action: Action, status: DeviceUnlockStatus) -> String? {
        let fits: Bool = switch action {
        case .enter, .forget: true
        case .remember, .rememberWithoutTouchID: status.saved == .none
        case .touchid: status.saved == .touchID
        case .unlock: status.saved == .withoutTouchID
        }
        guard fits else {
            return switch status.saved {
            case .touchID: "A code is saved. Type touchid to use it, or forget to remove it."
            case .withoutTouchID: "A code is saved. Type unlock to use it, or forget to remove it."
            case .none: "No code is saved for this device. Type enter, or remember to save it too."
            case .unavailable: "This Tether can’t save passcodes now. Type enter to type the code without saving it."
            }
        }
        if action == .remember, !status.isTouchIDAvailable {
            return "Touch ID isn’t available. Type remember without touchid to save the code in the Keychain alone."
        }
        return nil
    }

    private static func readHiddenCode() -> Passcode? {
        // One more than fits, so that a passcode that is too long is refused and not cut short.
        var buffer = [CChar](repeating: 0, count: Passcode.longestOnLockScreen + 2)
        defer { _ = buffer.withUnsafeMutableBytes { $0.initializeMemory(as: UInt8.self, repeating: 0) } }
        guard readpassphrase("Device passcode (hidden): ", &buffer, buffer.count, RPP_REQUIRE_TTY) != nil,
              let end = buffer.firstIndex(of: 0),
              let code = Passcode(String(decoding: buffer[..<end].map { UInt8(bitPattern: $0) }, as: UTF8.self)),
              code.isTypeableOnLockScreen else { return nil }
        return code
    }
}

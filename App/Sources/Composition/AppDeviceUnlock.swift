import Foundation
import TetherCore

/// Unlocks devices for agents, paired browsers and the `tether` command with either of the app's
/// saved passcodes: the one the mirror's Unlock keypad remembers, and the one Settings ▸ Automation
/// keeps for agents, which also unlocks an Android emulator.
struct AppDeviceUnlock: DeviceUnlockProvider {
    let keypad: any DeviceUnlockProvider
    let automation: DeviceAutomation

    func unlockStatus(of id: DeviceID, fresh: Bool) async -> DeviceUnlockStatus {
        var status = await keypad.unlockStatus(of: id, fresh: fresh)
        status.isAllowedForAgents = automation.mode.allowsAutomation
        if ![.touchID, .withoutTouchID].contains(status.saved), automation.hasPasscode(for: id), await automation.canUnlock(id) {
            status.canUnlock = true
            status.saved = .withoutTouchID
        }
        return status
    }

    func useSavedPasscode(
        on id: DeviceID, for client: String?, allowingWithoutTouchID: @escaping @Sendable () -> Bool
    ) async -> DeviceUnlockOutcome {
        if [.touchID, .withoutTouchID].contains(await keypad.unlockStatus(of: id, fresh: false).saved) || !automation.hasPasscode(for: id) {
            return await keypad.useSavedPasscode(on: id, for: client, allowingWithoutTouchID: allowingWithoutTouchID)
        }
        // Automation's copy never asks for a fingerprint.
        guard allowingWithoutTouchID() else {
            return .failed("The passcode is saved without Touch ID, and this request may not use it.")
        }
        let isPrompt = await keypad.unlockStatus(of: id, fresh: true).asksForPasscode
        return switch await automation.perform(isPrompt ? .passcodePrompt : .unlock, on: id, isPersonAsking: false) {
        case .done, .doneNotSaved: .unlocked
        case .rejected where isPrompt: .failed("The device did not take the saved passcode, and still asks for it.")
        case .rejected: .stillLocked
        case .noPasscode: .failed("No passcode is saved for this device.")
        case .unsupported: .failed("Tether can’t type on this device’s lock screen.")
        case .failed(let message): .failed(message)
        }
    }

    func enterPasscode(_ passcode: Passcode, on id: DeviceID, remembering memory: PasscodeMemory) async -> DeviceUnlockOutcome {
        await keypad.enterPasscode(passcode, on: id, remembering: memory)
    }

    /// Both copies: afterwards nothing is saved for the device.
    func forgetPasscode(of id: DeviceID) async throws {
        let hadPasscode = automation.hasPasscode(for: id)
        do { try automation.forgetPasscode(of: id) } catch { throw DeviceUnlockError("The Keychain didn’t answer the request.") }
        // A build signed ad hoc keeps no keypad passcodes: there is nothing more to forget.
        if hadPasscode, await keypad.unlockStatus(of: id, fresh: false).saved == .unavailable { return }
        try await keypad.forgetPasscode(of: id)
    }

    func openKeypad(on id: DeviceID, by typist: String) async throws { try await keypad.openKeypad(on: id, by: typist) }
    func pressKeys(_ keys: [LockScreenKey], on id: DeviceID, by typist: String) async throws {
        try await keypad.pressKeys(keys, on: id, by: typist)
    }
}

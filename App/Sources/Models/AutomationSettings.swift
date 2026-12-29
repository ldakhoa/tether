import Foundation
import Observation
import TetherCore
import TetherHost

extension Preferences {
    /// The mode Tether starts in: "always" when the person chose it, else ask. "Until Tether
    /// quits" is never written, so it never comes back.
    static func automationMode(in defaults: UserDefaults = .standard) -> AutomationMode {
        defaults.string(forKey: automationMode) == AutomationMode.always.rawValue ? .always : .ask
    }
}

extension AutomationMode {
    var title: String {
        switch self {
        case .ask: "Always Ask Me"
        case .untilQuit: "Allow Until Tether Quits"
        case .always: "Always Allow"
        }
    }
}

/// What the banner offers for a request Tether could do itself: unlocking a locked device or
/// entering its passcode in the system's prompt.
struct HandoffAutomationOffer: Equatable {
    /// A passcode is saved for the device; without one the banner asks for it.
    var hasSavedPasscode: Bool
    /// Tether is entering the passcode now.
    var isWorking = false
    /// Why the last try did not work.
    var failure: String?
    /// A passcode typed here is kept only until Tether quits (a build signed ad hoc).
    var keepsPasscodeUntilQuit = false
    /// What Tether does the next time.
    var mode = AutomationMode.ask
    /// The saved passcode is the one of the mirror's Unlock keypad, which only the person uses.
    var isKeypads = false
    /// Using it asks for a fingerprint.
    var asksForTouchID = false
}

/// Settings ▸ Automation, and the passcode in the handoff banner: the mode and the saved
/// passcodes. Only the person changes either, here or on the banner; no tool reaches this.
///
/// Passcodes go from the secure fields straight to the store; this model never holds one, and
/// what it shows (names, failures) never includes one.
@MainActor
@Observable
final class AutomationSettings {
    static let footer =
        "With Automation on, any connected agent can unlock your devices; use it for test devices or agents you trust."

    private(set) var mode: AutomationMode
    /// The devices with a saved passcode, by name.
    private(set) var saved: [SavedPasscode] = []
    /// Why reading or changing the saved passcodes failed, if it did.
    private(set) var storeError: String?
    /// Why Tether could not do a request, by request.
    private(set) var failures: [UUID: String] = [:]
    /// What the mirror's Unlock keypad has saved for the devices the banner asked about.
    private var keypadSaved: [DeviceID: PersonRequest.PasscodeOffer.Saved] = [:]

    let automation: DeviceAutomation
    /// Saved passcodes are forgotten when Tether quits: a build signed ad hoc keeps them in memory
    /// (`SecretStorage.adHocBuild`). Settings and the banner say so instead of naming the Keychain.
    let keepsPasscodesUntilQuit: Bool
    private let handoffs: HandoffCenter
    private let keypad: (any RequestPasscodes)?
    private let defaults: UserDefaults?

    /// - Parameters:
    ///   - store: where the mode is kept; nil (the demo, the tests) keeps it in memory.
    ///   - keepsPasscodesUntilQuit: whether `automation`'s store forgets them when Tether quits.
    ///   - keypad: the passcodes of the mirror's Unlock keypad, used where `automation` has none.
    init(
        automation: DeviceAutomation, handoffs: HandoffCenter, store: UserDefaults?, keepsPasscodesUntilQuit: Bool = false,
        keypad: (any RequestPasscodes)? = nil
    ) {
        self.automation = automation
        self.keypad = keypad
        self.keepsPasscodesUntilQuit = keepsPasscodesUntilQuit
        self.handoffs = handoffs
        self.defaults = store
        mode = store.map { Preferences.automationMode(in: $0) } ?? automation.mode
        automation.setMode(mode)
        refresh()
        // A passcode that did not work is forgotten by the automation; the list follows.
        automation.setOnPasscodesChanged { [weak self] in
            Task { @MainActor in self?.refresh() }
        }
    }

    // MARK: Mode

    func setMode(_ mode: AutomationMode) {
        self.mode = mode
        automation.setMode(mode)
        if mode == .always {
            defaults?.set(mode.rawValue, forKey: Preferences.automationMode)
        } else {
            defaults?.removeObject(forKey: Preferences.automationMode)
        }
    }

    // MARK: Saved passcodes

    /// The devices Tether can unlock: Android emulators, and real iPhones and iPads (through
    /// their input driver). Simulators have no passcode.
    static func supports(_ device: DeviceDescriptor) -> Bool {
        switch device.kind {
        case .emulator: device.platform == .android
        case .physical: device.platform == .iOS || device.platform == .iPadOS
        case .simulator: false
        }
    }

    /// The Saved Passcodes row, saying where they are kept.
    var savedPasscodesItem: SettingsItem {
        keepsPasscodesUntilQuit ? .savedPasscodesUntilQuit : .savedPasscodes
    }

    /// Where a passcode saved now is kept, for the Add sheet.
    var whereSaved: String {
        keepsPasscodesUntilQuit
            ? "This build is signed ad hoc, so it keeps it only until Tether quits"
            : "It is kept in your Keychain"
    }

    func hasPasscode(for deviceID: DeviceID) -> Bool {
        saved.contains { $0.deviceID == deviceID }
    }

    func refresh() {
        do {
            saved = try automation.store.saved()
            storeError = nil
        } catch {
            storeError = error.localizedDescription
        }
    }

    /// Saves the passcode typed for the device. False, with `storeError` set, when it could not.
    @discardableResult
    func save(_ text: String, for device: DeviceDescriptor) -> Bool {
        guard let passcode = Passcode(text) else {
            storeError = "Enter the device’s passcode."
            return false
        }
        do {
            try automation.savePasscode(passcode, for: device.id, deviceName: device.name)
            refresh()
            return true
        } catch {
            storeError = error.localizedDescription
            return false
        }
    }

    func remove(_ deviceID: DeviceID) {
        do {
            try automation.forgetPasscode(of: deviceID)
            refresh()
        } catch {
            storeError = error.localizedDescription
        }
    }

    // MARK: The banner

    /// What the banner offers for the request on the device; nil when Tether cannot do it (Face
    /// ID, purchases, an Apple Account password, a simulator, a request without a device).
    func offer(for item: HandoffCenter.Item, device: DeviceDescriptor?) -> HandoffAutomationOffer? {
        guard let device, item.deviceID == device.id, Self.supports(device),
              DeviceAutomation.action(for: item.request) != nil
        else { return nil }
        let keypads = hasPasscode(for: device.id) ? .none : keypadSaved[device.id] ?? .none
        return HandoffAutomationOffer(
            hasSavedPasscode: hasPasscode(for: device.id) || keypads != .none, isWorking: handoffs.entering.contains(item.id),
            failure: failures[item.id], keepsPasscodeUntilQuit: keepsPasscodesUntilQuit, mode: mode,
            isKeypads: keypads != .none, asksForTouchID: keypads == .touchID
        )
    }

    /// Looks up what the Unlock keypad has saved for the device, for `offer`.
    func refreshKeypad(for device: DeviceDescriptor) async {
        guard let keypad, Self.supports(device) else { return }
        keypadSaved[device.id] = await keypad.offer(for: device).saved
    }

    /// Let Tether Do It on a notification: enters the saved passcode and sets the mode.
    func letTetherDoIt(_ item: HandoffCenter.Item, device: DeviceDescriptor, mode: AutomationMode) async {
        await enterPasscode(HandoffPasscodeEntry(mode: mode), for: item, device: device)
    }

    /// Enters the passcode the person typed, or the saved one. When the device took it, the request
    /// is answered I'm Done, and only then the passcode is kept and the mode changed; otherwise the
    /// request stays, with the reason.
    func enterPasscode(_ entry: HandoffPasscodeEntry, for item: HandoffCenter.Item, device: DeviceDescriptor) async {
        guard let action = DeviceAutomation.action(for: item.request), item.deviceID == device.id else { return }
        let typed = entry.typed.map(Passcode.init)
        if case .some(nil) = typed {
            failures[item.id] = "Enter the device’s passcode."
            return
        }
        // A paired page may be entering one, and shows this one as it is entered.
        guard handoffs.beginEntering(item.id) != nil else { return }
        failures[item.id] = nil
        PersonInput.shared.note(device.id)
        let outcome = if case let passcode?? = typed {
            await automation.perform(action, with: passcode, on: device.id, savingAs: entry.remembers ? device.name : nil)
        } else if let keypad, !hasPasscode(for: device.id) {
            await keypad.useSaved(for: action, on: device, by: nil, allowingWithoutTouchID: { true })
        } else {
            await automation.perform(action, on: device.id)
        }
        handoffs.endEntering(item.id)
        refresh()
        await refreshKeypad(for: device)
        if let failure = Self.failure(outcome, deviceName: device.name) {
            // The prompt went away meanwhile: nobody sees the reason any more.
            if handoffs.item(item.id) != nil { failures[item.id] = failure }
            return
        }
        if outcome == .doneNotSaved {
            storeError = "The passcode for \(device.name) wasn’t saved."
        } else if let mode = entry.mode {
            setMode(mode)
        }
        handoffs.answer(item.id, with: .done)
    }

    /// What the banner says when Tether could not do it; nil when it did.
    static func failure(_ outcome: DeviceAutomation.Outcome, deviceName: String) -> String? {
        switch outcome {
        case .done, .doneNotSaved: nil
        case .noPasscode: "No passcode is saved for \(deviceName)."
        case .unsupported: "Tether can’t enter a passcode on \(deviceName)."
        case .rejected: "That passcode didn’t work, so Tether forgot it. Enter it again, or unlock \(deviceName) yourself."
        case .failed(let reason): reason
        }
    }
}

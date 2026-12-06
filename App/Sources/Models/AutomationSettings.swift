import Foundation
import Observation
import TetherCore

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
}

/// Settings ▸ Automation, and the handoff banner's "Let Tether Do It": the mode and the saved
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
    /// Requests Tether is entering a passcode for.
    private(set) var working: Set<UUID> = []
    /// Why Tether could not do a request, by request.
    private(set) var failures: [UUID: String] = [:]

    let automation: DeviceAutomation
    /// Saved passcodes are forgotten when Tether quits: a build signed ad hoc keeps them in memory
    /// (`SecretStorage.adHocBuild`). Settings and the banner say so instead of naming the Keychain.
    let keepsPasscodesUntilQuit: Bool
    private let handoffs: HandoffCenter
    private let defaults: UserDefaults?

    /// - Parameters:
    ///   - store: where the mode is kept; nil (the demo, the tests) keeps it in memory.
    ///   - keepsPasscodesUntilQuit: whether `automation`'s store forgets them when Tether quits.
    init(automation: DeviceAutomation, handoffs: HandoffCenter, store: UserDefaults?, keepsPasscodesUntilQuit: Bool = false) {
        self.automation = automation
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
            try automation.store.save(passcode, for: device.id, deviceName: device.name)
            refresh()
            return true
        } catch {
            storeError = error.localizedDescription
            return false
        }
    }

    func remove(_ deviceID: DeviceID) {
        do {
            try automation.store.remove(deviceID)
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
        return HandoffAutomationOffer(
            hasSavedPasscode: hasPasscode(for: device.id), isWorking: working.contains(item.id), failure: failures[item.id],
            keepsPasscodeUntilQuit: keepsPasscodesUntilQuit
        )
    }

    /// The banner's choice: sets the mode when one is given (Always, Only This Session), saves the
    /// passcode the person typed when there was none, and enters it. The request is answered
    /// I'm Done when that worked; otherwise it stays, with the reason.
    func letTetherDoIt(_ item: HandoffCenter.Item, device: DeviceDescriptor, mode: AutomationMode?, typed: String? = nil) async {
        guard let action = DeviceAutomation.action(for: item.request), item.deviceID == device.id,
              !working.contains(item.id)
        else { return }
        if let mode { setMode(mode) }
        if let typed, !typed.isEmpty {
            guard save(typed, for: device) else {
                failures[item.id] = storeError
                return
            }
        }
        working.insert(item.id)
        failures[item.id] = nil
        let outcome = await automation.perform(action, on: device.id)
        working.remove(item.id)
        if let failure = Self.failure(outcome, deviceName: device.name) {
            failures[item.id] = failure
        } else {
            handoffs.answer(item.id, with: .done)
        }
    }

    /// What the banner says when Tether could not do it; nil when it did.
    static func failure(_ outcome: DeviceAutomation.Outcome, deviceName: String) -> String? {
        switch outcome {
        case .done: nil
        case .noPasscode: "No passcode is saved for \(deviceName)."
        case .unsupported: "Tether can’t enter a passcode on \(deviceName)."
        case .rejected: "That passcode didn’t work, so Tether forgot it. Enter it again, or unlock \(deviceName) yourself."
        case .failed(let reason): reason
        }
    }
}

import Foundation
import Testing
@testable import Tether

struct LookinSettingTests {
    private func scratchDefaults() -> UserDefaults {
        let name = "LookinSettingTests-\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: name)!
        defaults.removePersistentDomain(forName: name)
        return defaults
    }

    @Test func agentsGetLookinToolsUnlessTurnedOff() {
        let defaults = scratchDefaults()
        #expect(Preferences.offersLookinTools(in: defaults))
        Preferences.register(in: defaults)
        #expect(Preferences.offersLookinTools(in: defaults))
        defaults.set(false, forKey: Preferences.lookinToolsEnabled)
        #expect(!Preferences.offersLookinTools(in: defaults))
    }

    @MainActor
    @Test func theDemoHasNoLookinClient() {
        #expect(AppEnvironment.demo().lookin == nil)
    }
}

struct KeyboardCapturePolicyTests {
    @Test func appShortcutsStayWithTetherByDefault() {
        let policy = KeyboardCapturePolicy.default
        #expect(policy == .keepAppShortcuts)
        #expect(!policy.sendsShortcutToDevice(key: "q", command: true, otherModifiers: false))
        #expect(!policy.sendsShortcutToDevice(key: "W", command: true, otherModifiers: false))
        #expect(policy.sendsShortcutToDevice(key: "c", command: true, otherModifiers: false))
        // ⇧⌘H (Home on a hardware keyboard) is not Hide.
        #expect(policy.sendsShortcutToDevice(key: "h", command: true, otherModifiers: true))
        #expect(policy.sendsShortcutToDevice(key: "a", command: false, otherModifiers: true))
    }

    @Test func theOtherPoliciesSendAllOrNothing() {
        #expect(KeyboardCapturePolicy.allShortcuts.sendsShortcutToDevice(key: "q", command: true, otherModifiers: false))
        #expect(!KeyboardCapturePolicy.typingOnly.sendsShortcutToDevice(key: "c", command: true, otherModifiers: false))
    }

    @Test func settingsDefaults() {
        let name = "KeyboardCapturePolicyTests-\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: name)!
        defaults.removePersistentDomain(forName: name)
        #expect(Preferences.keyboardCapturePolicy(in: defaults) == .default)
        #expect(!Preferences.stopsSimulatorsOnQuit(in: defaults))
        defaults.set("typingOnly", forKey: Preferences.keyboardCapturePolicy)
        defaults.set(true, forKey: Preferences.stopSimulatorsOnQuit)
        #expect(Preferences.keyboardCapturePolicy(in: defaults) == .typingOnly)
        #expect(Preferences.stopsSimulatorsOnQuit(in: defaults))
    }
}

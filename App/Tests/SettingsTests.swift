import Foundation
import Testing
@testable import Tether

struct JevSettingTests {
    @Test func permissionIsOffUntilOneAppIsSelectedAndCanOverrideTheLaunchDefault() throws {
        let name = "JevSettings-\(UUID().uuidString)"
        let defaults = try #require(UserDefaults(suiteName: name))
        defer { defaults.removePersistentDomain(forName: name) }
        Preferences.register(in: defaults, jevDefault: nil)
        #expect(Preferences.allowedJevBundleID(in: defaults) == nil)
        Preferences.register(in: defaults, jevDefault: "com.example.Start")
        #expect(Preferences.allowedJevBundleID(in: defaults) == "com.example.Start")
        defaults.set("com.example.Sample", forKey: Preferences.jevBundleID)
        #expect(Preferences.allowedJevBundleID(in: defaults) == "com.example.Sample")
        defaults.set("", forKey: Preferences.jevBundleID)
        Preferences.register(in: defaults, jevDefault: "com.example.Start")
        #expect(Preferences.allowedJevBundleID(in: defaults) == nil)
    }

    @Test func scopeRequiresOneNonSystemBundleID() {
        for input in ["", " ", "*", "com.apple.Preferences", "COM.Apple.Test", "com.example.*", "a b", "a..b", ".test"] {
            #expect(Preferences.validJevBundleID(input) == nil)
        }
        #expect(Preferences.validJevBundleID(" com.example.My-App2 ") == "com.example.My-App2")
    }
}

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

import Foundation
import Testing
import TetherAgent
import TetherCore
@testable import Tether

struct JevSettingTests {
    @Test func switchingOnAllowsAllAppsAndDisablingOverridesOlderGrants() throws {
        let name = "JevSettings-\(UUID().uuidString)"
        let defaults = try #require(UserDefaults(suiteName: name))
        defer { defaults.removePersistentDomain(forName: name) }
        Preferences.register(in: defaults, jevDefault: nil)
        #expect(Preferences.jevScope(in: defaults) == .off)
        Preferences.register(in: defaults, jevDefault: "com.example.Start")
        #expect(Preferences.jevScope(in: defaults) == .app("com.example.Start"))
        defaults.set("com.example.Sample", forKey: Preferences.jevBundleID)
        #expect(Preferences.jevScope(in: defaults) == .app("com.example.Sample"))
        defaults.set(true, forKey: Preferences.jevEnabled)
        #expect(Preferences.jevScope(in: defaults) == .allApps)
        defaults.set(false, forKey: Preferences.jevEnabled)
        Preferences.register(in: defaults, jevDefault: "com.example.Start")
        #expect(Preferences.jevScope(in: defaults) == .off)
    }

    @Test func legacyPreferencesNeverAuthorizeAllApps() {
        for input in ["", " ", "*", "com.apple.Preferences", "COM.Apple.Test", "com.example.*", "a b", "a..b", ".test"] {
            #expect(JevScope(legacyBundleID: input) == .off)
        }
        #expect(JevScope(legacyBundleID: " com.example.My-App2 ") == .app("com.example.My-App2"))
    }
}

/// Records what the `run_goal` switch sends to the server.
private final class RecordingRunGoalControl: RunGoalControl, @unchecked Sendable {
    private let lock = NSLock()
    private var recorded: [Bool] = []
    var sent: [Bool] { lock.withLock { recorded } }
    func setRunGoalEnabled(_ enabled: Bool) { lock.withLock { recorded.append(enabled) } }
    func runGoalSources() -> [RunGoalSource] {
        [RunGoalSource(id: "codex", title: "Codex", program: "/opt/example/codex", model: "small", effort: nil, problem: nil)]
    }
}

/// Settings ▸ Agents ▸ Goals: the `run_goal` switch is off until the person turns it on, is kept
/// in the preferences, reaches the running server, and stays off in the demo.
@MainActor
struct RunGoalSettingTests {
    private typealias Control = RecordingRunGoalControl

    private func scratchDefaults() throws -> (UserDefaults, String) {
        let name = "RunGoalSettingTests-\(UUID().uuidString)"
        return (try #require(UserDefaults(suiteName: name)), name)
    }

    @Test func theSwitchIsKeptAndAppliedToTheRunningServer() async throws {
        let (defaults, name) = try scratchDefaults()
        defer { defaults.removePersistentDomain(forName: name) }
        Preferences.register(in: defaults)
        #expect(!Preferences.runsGoals(in: defaults))

        let control = Control()
        let model = RunGoalModel(control: control, store: defaults, canChange: true)
        #expect(!model.isEnabled)
        model.setEnabled(true)
        #expect(model.isEnabled)
        #expect(Preferences.runsGoals(in: defaults))
        #expect(control.sent == [true])
        // The same value again sends nothing.
        model.setEnabled(true)
        #expect(control.sent == [true])

        // The next launch starts with what was kept.
        #expect(RunGoalModel(control: Control(), store: defaults, canChange: true).isEnabled)
        model.setEnabled(false)
        #expect(control.sent == [true, false])
        #expect(!Preferences.runsGoals(in: defaults))

        #expect(model.sources == nil)
        await model.refresh()
        #expect(model.sources?.map(\.id) == ["codex"])
    }

    @Test func theDemoKeepsTheSwitchOffAndStartsNothing() async throws {
        let (defaults, name) = try scratchDefaults()
        defer { defaults.removePersistentDomain(forName: name) }
        defaults.set(true, forKey: Preferences.runGoalEnabled)
        let control = Control()
        let model = RunGoalModel(control: control, store: defaults, canChange: false)
        #expect(!model.isEnabled)
        model.setEnabled(true)
        #expect(!model.isEnabled)
        #expect(control.sent.isEmpty)

        // The demo app's own model: no server switch, nothing kept, the three agents listed.
        #expect(AppEnvironment.demo().runGoal == nil)
        #expect(!Preferences.runsGoals(in: nil))
        let demo = AppModel(environment: AppEnvironment.demo()).runGoal
        #expect(!demo.canChange && !demo.isEnabled)
        await demo.refresh()
        #expect(demo.sources?.map(\.id) == ["claude_code", "codex", "antigravity"])
    }

    @Test func settingsShowsTheCoresTitleAndItsSentenceAboutTheScreen() {
        #expect(SettingsItem.runGoal.title == RunGoalSetting.title)
        #expect(SettingsItem.runGoal.detail.contains("The text of each screen the model works on goes to that program's vendor"))
        #expect(SettingsPane.agents.items.contains(.runGoal))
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

struct USBMirrorPreferenceTests {
    @Test func theSharpestPictureIsTheDefault() {
        let name = "USBMirrorPreferenceTests-\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: name)!
        defaults.removePersistentDomain(forName: name)
        #expect(Preferences.usbMirror(in: defaults) == .sharpestPicture)
        defaults.set("withSound", forKey: Preferences.usbMirror)
        #expect(Preferences.usbMirror(in: defaults) == .withSound)
        // A value from a later version.
        defaults.set("both", forKey: Preferences.usbMirror)
        #expect(Preferences.usbMirror(in: defaults) == .sharpestPicture)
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

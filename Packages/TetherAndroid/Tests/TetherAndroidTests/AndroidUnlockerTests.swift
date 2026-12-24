import Foundation
import Synchronization
import Testing
import TetherCore

@testable import TetherAndroid

/// Output captured from an Android 10 emulator with a PIN, on the lock screen and its PIN pad.
private enum LockDumps {
    static let unlocked = """
         User "Owner" (id=0, flags=0x13) (current): trusted=0, trustManaged=0, deviceLocked=0, strongAuthRequired=0x0
                mIsShowing=false
        """
    static let locked = """
         User "Owner" (id=0, flags=0x13) (current): trusted=0, trustManaged=0, deviceLocked=1, strongAuthRequired=0x0
                mIsShowing=true
        """
    static let keyguardClock = """
          mCurrentFocus=Window{15de174 u0 StatusBar}
        resource-id="com.android.systemui:id/keyguard_bottom_area"
        resource-id="com.android.systemui:id/keyguard_clock_container"
        resource-id="com.android.systemui:id/keyguard_status_view"
        """
    static let pinBouncer = """
          mCurrentFocus=Window{15de174 u0 StatusBar}
        resource-id="com.android.systemui:id/keyguard_host_view"
        resource-id="com.android.systemui:id/keyguard_pin_view"
        resource-id="com.android.systemui:id/keyguard_security_container"
        resource-id="com.android.systemui:id/pinEntry"
        """
    static let appTextField = """
          mCurrentFocus=Window{5d7a0a6 u0 com.example.notes/com.example.notes.EditActivity}
        resource-id="com.android.systemui:id/pinEntry"
        resource-id="com.example.notes:id/body"
        """
    static let settingsPrompt = """
          mCurrentFocus=Window{9a1 u0 com.android.settings/com.android.settings.password.ConfirmLockPassword$InternalActivity}
        resource-id="com.android.settings:id/password_entry"
        """
}

struct AndroidLockParsingTests {
    @Test func readsTheLockStateOfTheCurrentUser() {
        #expect(AndroidLockParsing.deviceLocked(LockDumps.locked) == true)
        #expect(AndroidLockParsing.deviceLocked(LockDumps.unlocked) == false)
        #expect(AndroidLockParsing.deviceLocked("mIsShowing=true") == nil)
        #expect(AndroidLockParsing.keyguardShowing(LockDumps.locked) == true)
        #expect(AndroidLockParsing.keyguardShowing(LockDumps.unlocked) == false)
    }

    @Test func readsTheFocusedWindow() {
        #expect(AndroidLockParsing.focusedWindow(LockDumps.pinBouncer) == "StatusBar")
        #expect(AndroidLockParsing.focusedWindow(LockDumps.appTextField) == "com.example.notes/com.example.notes.EditActivity")
        #expect(AndroidLockParsing.focusedWindow("nothing") == nil)
    }

    @Test func onlyTheKeyguardsEntryCounts() {
        #expect(AndroidLockParsing.showsPasscodeEntry(LockDumps.pinBouncer))
        #expect(AndroidLockParsing.showsPasscodeEntry(LockDumps.settingsPrompt))
        // The clock face of the keyguard has no entry yet.
        #expect(!AndroidLockParsing.showsPasscodeEntry(LockDumps.keyguardClock))
        // An app's window never counts, whatever its fields are called.
        #expect(!AndroidLockParsing.showsPasscodeEntry(LockDumps.appTextField))
    }
}

/// A scripted emulator shell: answers lock and screen queries from its state and records commands.
private final class ScriptedLockShell: Sendable {
    struct State {
        var locked = true
        var bouncer = false
        var screen = LockDumps.keyguardClock
        var pin = "2468"
        var commands: [String] = []
    }

    let state = Mutex(State())

    var commands: [String] { state.withLock { $0.commands } }

    func run(_ command: String) throws -> String {
        try state.withLock { state in
            state.commands.append(command)
            if command.hasPrefix("dumpsys trust") { return state.locked ? LockDumps.locked : LockDumps.unlocked }
            if command.contains("input keyevent 82") {
                if state.locked { state.bouncer = true }
                return ""
            }
            if command.hasPrefix("dumpsys window | grep -m1 mCurrentFocus") {
                return state.bouncer ? LockDumps.pinBouncer : state.screen
            }
            if command.hasPrefix("input text ") {
                if command.contains("'\(state.pin)'") {
                    state.locked = false
                    state.bouncer = false
                    state.screen = LockDumps.appTextField
                }
                return ""
            }
            throw DeviceError.operationFailed("unexpected command")
        }
    }

    var unlocker: AndroidUnlocker { AndroidUnlocker { [self] in try run($0) } }
}

struct AndroidUnlockerTests {
    @Test func unlocksWithTheRightPIN() async throws {
        let shell = ScriptedLockShell()
        let entry = PasscodeEntry(unlocker: shell.unlocker, settleTimeout: .seconds(1), checkInterval: .milliseconds(10))
        let result = await entry.unlock(with: try #require(Passcode("2468")))
        #expect(result == .accepted)
        let typed = shell.commands.filter { $0.hasPrefix("input text") }
        #expect(typed == ["input text '2468' && input keyevent 66"])
        // Woken and the entry brought up before typing.
        let wake = try #require(shell.commands.firstIndex { $0.contains("input keyevent 224") && $0.contains("input keyevent 82") })
        let type = try #require(shell.commands.firstIndex { $0.hasPrefix("input text") })
        #expect(wake < type)
    }

    @Test func aWrongPINIsTypedOnce() async throws {
        let shell = ScriptedLockShell()
        let entry = PasscodeEntry(unlocker: shell.unlocker, settleTimeout: .seconds(1), checkInterval: .milliseconds(10))
        let result = await entry.unlock(with: try #require(Passcode("0000")))
        #expect(result == .rejected)
        #expect(shell.commands.filter { $0.hasPrefix("input text") }.count == 1)
    }

    @Test func nothingIsTypedIntoAnAppsField() async throws {
        let shell = ScriptedLockShell()
        shell.state.withLock {
            $0.locked = false
            $0.screen = LockDumps.appTextField
        }
        let entry = PasscodeEntry(unlocker: shell.unlocker, settleTimeout: .seconds(1), checkInterval: .milliseconds(10))
        #expect(await entry.unlock(with: try #require(Passcode("2468"))) == .notLocked)
        #expect(await entry.answerPrompt(with: try #require(Passcode("2468"))) == .noEntry)
        #expect(!shell.commands.contains { $0.hasPrefix("input text") })
    }

    @Test func aPasscodeIsNeverCutShortOnceItIsOnItsWay() async throws {
        let finished = Mutex(false)
        let unlocker = AndroidUnlocker { _ in
            try await Task.sleep(for: .milliseconds(100))
            finished.withLock { $0 = true }
            return ""
        }
        let started = Mutex(false)
        let typing = Task { try await unlocker.type(try #require(Passcode("2468"))) { started.withLock { $0 = true } } }
        while !started.withLock({ $0 }) { try await Task.sleep(for: .milliseconds(1)) }
        typing.cancel()
        try await typing.value
        #expect(finished.withLock { $0 })
    }

    @Test func aTypingErrorNeverRepeatsTheCommand() async throws {
        let unlocker = AndroidUnlocker { command in
            throw DeviceError.operationFailed("adb failed: \(command)")
        }
        do {
            try await unlocker.type(try #require(Passcode("2468")))
            Issue.record("expected an error")
        } catch {
            #expect(!"\(error)".contains("2468"))
            #expect(!error.localizedDescription.contains("2468"))
        }
    }
}

import Foundation
import TetherCore

/// Unlocks an Android emulator for Automation, all through adb: wakes it, presses Menu on the
/// keyguard to bring up its PIN or password entry, types the passcode and presses Enter. It types only when
/// the focused window is System UI's keyguard (or Settings' own credential prompt) and the screen
/// holds its PIN or password field.
public struct AndroidUnlocker: DeviceUnlocker {
    /// Runs a command in the emulator's shell and returns its output.
    public typealias Shell = @Sendable (String) async throws -> String

    private let shell: Shell
    private let readScreen: Shell

    public init(session: AndroidSession) {
        shell = { command in try await session.runShell(command, timeout: .seconds(30)).output }
        readScreen = { command in try await session.runUiAutomator(command, timeout: .seconds(30)) }
    }

    /// With a scripted shell, for tests.
    public init(shell: @escaping Shell) {
        self.shell = shell
        self.readScreen = shell
    }

    public func isLocked() async throws -> Bool? {
        let output = try await shell("dumpsys trust | grep -m1 '(current)'; dumpsys window policy | grep -m1 'mIsShowing='")
        return AndroidLockParsing.deviceLocked(output) ?? AndroidLockParsing.keyguardShowing(output)
    }

    public func showPasscodeEntry() async throws {
        // KEYCODE_WAKEUP turns the screen on and does nothing when it is on; KEYCODE_MENU on the
        // keyguard brings up its PIN, pattern or password entry. (`wm dismiss-keyguard` did not on
        // an Android 10 emulator.) Called only while the device is locked, so no app gets the key.
        _ = try await shell(
            "input keyevent \(AndroidLockParsing.wakeUpKeyCode); sleep 1; input keyevent \(AndroidLockParsing.menuKeyCode)"
        )
    }

    public func isShowingPasscodeEntry() async throws -> Bool {
        let path = "/data/local/tmp/tether-lock.xml"
        let output = try await readScreen(
            "dumpsys window | grep -m1 mCurrentFocus; uiautomator dump \(path) >/dev/null 2>&1 && grep -oE 'resource-id=\"[^\"]*\"' \(path) | sort -u; rm -f \(path)"
        )
        return AndroidLockParsing.showsPasscodeEntry(output)
    }

    public func type(_ passcode: Passcode, onFirstKey: @escaping @Sendable () -> Void) async throws {
        let typing = passcode.withText { AndroidInjectedKeys.textCommands($0[...]) }
        let command = (typing + ["input keyevent \(AndroidLockParsing.enterKeyCode)"]).joined(separator: " && ")
        try Task.checkCancellation()
        onFirstKey()
        do {
            // Also when the caller is cancelled: a passcode without its Enter stays in the field
            // and spoils the next one.
            _ = try await Task { [shell] in try await shell(command) }.value
        } catch {
            // The error could repeat the command.
            throw DeviceError.operationFailed("Typing on the lock screen failed.")
        }
    }
}

/// Reads the lock state from `dumpsys` and the screen from `uiautomator`.
public enum AndroidLockParsing {
    static let wakeUpKeyCode = 224
    static let enterKeyCode = 66
    static let menuKeyCode = 82

    /// The resource IDs of the keyguard's PIN and password fields, and of Settings' prompt that
    /// confirms the screen lock.
    static let entryIDs = [
        "com.android.systemui:id/pinEntry",
        "com.android.systemui:id/passwordEntry",
        "com.android.settings:id/password_entry",
    ]

    /// `deviceLocked=` of the current user in `dumpsys trust`; nil when it is not there.
    public static func deviceLocked(_ output: String) -> Bool? {
        for line in output.split(whereSeparator: \.isNewline) where line.contains("(current)") {
            if let match = line.firstMatch(of: /deviceLocked=(\d)/) { return match.1 == "1" }
        }
        return nil
    }

    /// `mIsShowing=` in `dumpsys window policy`: whether the keyguard shows.
    public static func keyguardShowing(_ output: String) -> Bool? {
        output.firstMatch(of: /mIsShowing=(true|false)/).map { $0.1 == "true" }
    }

    /// The window `mCurrentFocus` names, e.g. "StatusBar" or "com.example/com.example.Main".
    public static func focusedWindow(_ output: String) -> String? {
        guard let match = output.firstMatch(of: #/mCurrentFocus=Window\{\S+ \S+ ([^}]+)\}/#) else { return nil }
        return String(match.1).trimmingCharacters(in: .whitespaces)
    }

    /// Whether the screen shows the keyguard's PIN or password entry, or Settings' credential
    /// prompt: the focus is on System UI's keyguard window (or that prompt) and the field is
    /// there. An app's own text field never counts.
    public static func showsPasscodeEntry(_ output: String) -> Bool {
        guard let focus = focusedWindow(output) else { return false }
        // The keyguard is drawn in System UI's status bar window (NotificationShade from Android 11).
        let keyguard = ["StatusBar", "NotificationShade", "Keyguard", "Bouncer"].contains(focus)
        let credentialPrompt = focus.hasPrefix("com.android.settings/") && focus.contains("ConfirmLock")
        guard keyguard || credentialPrompt else { return false }
        let ids = Set(output.matches(of: /resource-id="([^"]*)"/).map { String($0.1) })
        if keyguard {
            return ids.contains(entryIDs[0]) || ids.contains(entryIDs[1])
        }
        return ids.contains(entryIDs[2])
    }
}

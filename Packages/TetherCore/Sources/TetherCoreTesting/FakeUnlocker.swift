import Foundation
import Synchronization
import TetherCore

/// A device lock for tests of Automation: locked or not, a passcode that opens it, and whether
/// the passcode entry is on screen. Records what was typed, so tests can count tries and check
/// that nothing was typed off the lock screen.
public final class FakeUnlocker: DeviceUnlocker {
    private struct State {
        var locked: Bool?
        var correct: String
        /// Whether `showPasscodeEntry` brings the entry up (false: an app's screen stays).
        var entryAppears: Bool
        var showingEntry: Bool
        var typed: [String] = []
        var woken = 0
    }

    private let state: Mutex<State>

    /// - Parameters:
    ///   - locked: nil when the lock state cannot be read.
    ///   - showingEntry: the passcode entry is on screen already (a passcode prompt).
    public init(locked: Bool? = true, correct: String = "1357", entryAppears: Bool = true, showingEntry: Bool = false) {
        state = Mutex(State(locked: locked, correct: correct, entryAppears: entryAppears, showingEntry: showingEntry))
    }

    /// Everything typed, in order.
    public var typed: [String] { state.withLock { $0.typed } }
    public var wakeCount: Int { state.withLock { $0.woken } }
    public var locked: Bool? { state.withLock { $0.locked } }

    public func lock() {
        state.withLock {
            $0.locked = true
            $0.showingEntry = false
        }
    }

    public func showPrompt() {
        state.withLock { $0.showingEntry = true }
    }

    public func isLocked() async throws -> Bool? {
        state.withLock { $0.locked }
    }

    public func showPasscodeEntry() async throws {
        state.withLock { state in
            state.woken += 1
            if state.entryAppears { state.showingEntry = true }
        }
    }

    public func isShowingPasscodeEntry() async throws -> Bool {
        state.withLock { $0.showingEntry }
    }

    public func type(_ passcode: Passcode) async throws {
        let text = passcode.withText { $0 }
        state.withLock { state in
            state.typed.append(text)
            if text == state.correct {
                state.locked = false
                state.showingEntry = false
            }
        }
    }
}

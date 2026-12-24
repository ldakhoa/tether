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
        /// How many readings of the lock state fail once something was typed.
        var failingReadings = 0
        var failsBeforeTyping = false
        /// How many readings after typing a prompt with a wrong passcode takes until someone cancels it.
        var readingsUntilCancelled: Int?
        var isUnclearAfterTyping = false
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

    /// The device stops answering after the next passcode, for `readings` readings.
    public func failReadingsAfterTyping(_ readings: Int) { state.withLock { $0.failingReadings = readings } }
    /// Whether typing fails before anything reached the device.
    public func failBeforeTyping(_ fails: Bool) { state.withLock { $0.failsBeforeTyping = fails } }

    /// Someone cancels a prompt that did not take the passcode, after `readings` readings of it.
    public func cancelPrompt(afterReadings readings: Int) { state.withLock { $0.readingsUntilCancelled = readings } }
    /// Whether the screen no longer tells an entry from something else once a passcode was typed.
    public func isUnclearAfterTyping(_ isUnclear: Bool) { state.withLock { $0.isUnclearAfterTyping = isUnclear } }

    public func isLocked() async throws -> Bool? {
        try state.withLock { state in
            if !state.typed.isEmpty, state.failingReadings > 0 {
                state.failingReadings -= 1
                throw DeviceError.operationFailed("The device did not answer.")
            }
            return state.locked
        }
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

    public func isPasscodeEntryGone() async throws -> Bool? {
        state.withLock { state in
            if state.isUnclearAfterTyping { return nil }
            if let left = state.readingsUntilCancelled {
                state.readingsUntilCancelled = left - 1
                if left <= 0 { state.showingEntry = false }
            }
            return !state.showingEntry
        }
    }

    public func type(_ passcode: Passcode, onFirstKey: @escaping @Sendable () -> Void) async throws {
        if state.withLock({ $0.failsBeforeTyping }) { throw DeviceError.operationFailed("The entry went away.") }
        onFirstKey()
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

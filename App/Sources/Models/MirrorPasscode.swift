import Observation
import TetherCore
import TetherPhysical

extension MirrorPasscode {
    /// Only the opt-in keypad collects digits. Take and clear each attempt before any
    /// asynchronous work so a rejected code cannot become the next code's prefix.
    struct Draft: CustomReflectable {
        var enabled = false { didSet { digits = "" } }
        /// Nil for any other length: Return then says that the code is complete.
        var length: Int? = 6 { didSet { digits = "" } }
        /// Off keeps the passcode in the Keychain alone: one click then unlocks the device.
        var requiresTouchID = true
        private var digits = ""
        var count: Int { digits.count }
        var customMirror: Mirror { Mirror(self, children: [], displayStyle: .struct) }

        mutating func delete() {
            if !digits.isEmpty { digits.removeLast() }
        }

        mutating func append(_ digit: Int) -> Passcode? {
            guard enabled, (0...9).contains(digit), digits.count < Passcode.longestOnLockScreen else { return nil }
            digits += String(digit)
            return digits.count == length ? take() : nil
        }

        /// The code so far, when its length is not known ahead.
        mutating func submit() -> Passcode? { enabled && length == nil ? take() : nil }

        private mutating func take() -> Passcode? {
            defer { digits = "" }
            return Passcode(digits)
        }
    }

    /// A dispatched key or a missing lock reading is never evidence of success.
    @MainActor
    static func rememberAfterUnlock(_ value: Passcode, verify: () async throws -> Bool,
                                    save: (Passcode) async throws -> Void) async throws -> Bool {
        guard try await verify() else { return false }
        try Task.checkCancellation()
        try await save(value)
        return true
    }
}

/// The keys clicked on the Unlock keypad, sent in the order of the clicks. Sending takes a moment,
/// so what is clicked meanwhile waits and goes out together, and no click is lost.
@MainActor @Observable
final class LockScreenKeys {
    typealias Input = PhysicalDeviceSession.LockScreenInput

    private(set) var failed = false
    /// Why the last keys were not sent, when somebody else is typing. The next key begins again.
    private(set) var refusal: String?
    /// Whether the keypad still shows. The Touch ID prompt can close it, and so does another click
    /// on the Mac; what was asked for goes on, and says elsewhere how it ended.
    @ObservationIgnored var isOnScreen = true
    @ObservationIgnored private var waiting: [Input] = []
    @ObservationIgnored private var sending: Task<Void, Never>?
    @ObservationIgnored private var beginsAgain = false

    func press(_ input: Input, send: @escaping @MainActor ([Input]) async throws -> Void) {
        guard !failed else { return }
        if beginsAgain {
            beginsAgain = false
            waiting += [.showKeypad, .clear]
        }
        refusal = nil
        waiting.append(input)
        guard sending == nil else { return }
        sending = Task {
            defer { sending = nil }
            do {
                while !waiting.isEmpty {
                    let inputs = waiting
                    waiting = []
                    try await send(inputs)
                }
            } catch let error as DeviceUnlockError where error.isBusy {
                waiting = []
                beginsAgain = true
                refusal = error.message
            } catch {
                waiting = []
                failed = true
            }
        }
    }

    /// Returns when every key clicked so far is out.
    func finish() async { await sending?.value }
}

// Unlocking a real iPhone or iPad with its passcode, the same way for the browser page, agents,
// the `tether` command and the terminal of `tether serve`. The Mac app's mirror has its own keypad
// over the same saved passcodes.

/// What can be done about a device's lock screen now.
public struct DeviceUnlockStatus: Equatable, Sendable {
    /// Whether a passcode is saved for the device, and what it takes to use it.
    public enum Saved: String, Sendable {
        case none
        /// Opened only by a fingerprint at this Mac.
        case touchID = "touch_id"
        /// In the Keychain alone.
        case withoutTouchID = "without_touch_id"
        /// This Tether keeps no passcodes, or the Keychain does not answer.
        case unavailable
    }

    /// Tether can type on this device's lock screen.
    public var canUnlock: Bool
    /// Nil when the device does not say.
    public var isLocked: Bool?
    public var saved: Saved
    /// This Mac can keep a passcode behind Touch ID now.
    public var isTouchIDAvailable: Bool
    /// The person allowed agents to use saved passcodes ahead of time (Settings ▸ Automation).
    public var isAllowedForAgents: Bool
    /// The device is not locked and shows a prompt for its passcode, which the same requests answer.
    public var asksForPasscode: Bool

    public init(
        canUnlock: Bool, isLocked: Bool? = nil, saved: Saved = .none, isTouchIDAvailable: Bool = false,
        isAllowedForAgents: Bool = false, asksForPasscode: Bool = false
    ) {
        self.canUnlock = canUnlock
        self.isLocked = isLocked
        self.saved = saved
        self.isTouchIDAvailable = isTouchIDAvailable
        self.isAllowedForAgents = isAllowedForAgents
        self.asksForPasscode = asksForPasscode
    }
}

/// The prompts devices show for their passcode while they are not locked, for example before iOS lets
/// Tether's test runner start.
public struct PasscodePrompts: Sendable {
    /// Whether the device shows one that Tether has seen.
    public var isShown: @Sendable (DeviceID) async -> Bool
    /// Types the passcode into it, once.
    public var answer: @Sendable (Passcode, DeviceID) async -> PasscodeEntryResult

    public init(
        isShown: @escaping @Sendable (DeviceID) async -> Bool,
        answer: @escaping @Sendable (Passcode, DeviceID) async -> PasscodeEntryResult
    ) {
        self.isShown = isShown
        self.answer = answer
    }
}

/// Whether to save a passcode once it has unlocked its device.
public enum PasscodeMemory: String, Sendable {
    case no
    case touchID = "touch_id"
    case withoutTouchID = "without_touch_id"
}

/// How one try went. A passcode is sent once and never again by itself.
public enum DeviceUnlockOutcome: Equatable, Sendable {
    /// The device said that it is unlocked, or its prompt for the passcode went away.
    case unlocked
    /// The same, but the passcode could not be saved.
    case unlockedNotSaved
    /// The device took the passcode and is still locked.
    case stillLocked
    /// The Touch ID prompt was dismissed; nothing was sent.
    case cancelled
    /// A sentence for the person. Never the passcode.
    case failed(String)
}

/// A key of the lock screen's keypad.
public enum LockScreenKey: Equatable, Sendable {
    case digit(Int), delete, submit
}

/// Unlocks devices for whoever asks; whether they may is for the caller to decide first. Nothing
/// it returns or throws contains a passcode.
public protocol DeviceUnlockProvider: Sendable {
    /// - Parameter fresh: Ask the device whether it is locked, which takes a second or more over
    ///   Wi-Fi. Without it the answer is what the device last said.
    func unlockStatus(of id: DeviceID, fresh: Bool) async -> DeviceUnlockStatus
    /// Uses the saved passcode. One kept behind Touch ID asks for a fingerprint at this Mac, and
    /// the prompt says that `client` is asking. Cancelling the call takes the prompt down.
    ///
    /// - Parameter allowingWithoutTouchID: Whether this caller may use a passcode that needs no
    ///   fingerprint. Asked right before the passcode is read, so that taking the permission back
    ///   counts for a request that is already waiting.
    func useSavedPasscode(
        on id: DeviceID, for client: String?, allowingWithoutTouchID: @escaping @Sendable () -> Bool
    ) async -> DeviceUnlockOutcome
    func enterPasscode(_ passcode: Passcode, on id: DeviceID, remembering memory: PasscodeMemory) async -> DeviceUnlockOutcome
    /// Removes the saved passcode. Does nothing when there is none.
    func forgetPasscode(of id: DeviceID) async throws
    /// Brings up the device's own keypad with an empty field.
    ///
    /// - Parameter typist: Tells one keypad from another. The device has one passcode field, so while
    ///   somebody's digits are in it everyone else is refused with an error that `isBusy`.
    func openKeypad(on id: DeviceID, by typist: String) async throws
    /// Presses keys in order. Only the device knows whether they made its passcode. After an error
    /// that `isBusy` the keypad has to be opened again.
    func pressKeys(_ keys: [LockScreenKey], on id: DeviceID, by typist: String) async throws
}

/// Why a device's lock screen cannot be used, as a sentence for the person.
public struct DeviceUnlockError: Error, Equatable, Sendable, CustomStringConvertible {
    public let message: String
    /// Somebody else is using the lock screen now; trying again later can work.
    public let isBusy: Bool

    public init(_ message: String, isBusy: Bool = false) {
        self.message = message
        self.isBusy = isBusy
    }

    public var description: String { message }
}

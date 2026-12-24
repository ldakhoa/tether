import CoreGraphics
import Foundation
import TetherCore

/// Unlocks a real iPhone or iPad for Automation through its input driver (the XCUITest runner
/// Set Up Control… installs): presses Home to wake it, swipes up for the passcode keypad, and taps
/// the passcode's digits on the keypad it reads from the screen. A passcode with letters is typed
/// into the passcode field instead. It types only while the screen shows a passcode keypad or
/// field that `PromptRecognizer` reads as the system's passcode entry. Reading the screen does not
/// start that runner where the device can be read without it: its start may be what waits for the
/// passcode.
///
/// Not tried on a real device yet: it is built on the session's own input and tree, the same
/// calls `handle_alert` uses.
public struct KeypadUnlocker: DeviceUnlocker {
    public var session: any DeviceSession
    public var recognizer: PromptRecognizer
    var sleep: @Sendable (Duration) async throws -> Void
    /// Runs what it is given while nothing else types on the device's lock screen, after deleting
    /// up to `leftovers` characters that may still be in its passcode field.
    public var alone: @Sendable (_ leftovers: Int, _ body: @escaping @Sendable () async throws -> Void) async throws -> Void
        = { _, body in try await body() }
    /// What the device itself says about its lock; nil when it does not say. Without it only the
    /// screen is read, which tells a locked device by its words.
    public var lockState: (@Sendable () async -> Bool?)?

    public init(session: any DeviceSession, recognizer: PromptRecognizer = PromptRecognizer()) {
        self.init(session: session, recognizer: recognizer) { try await Task.sleep(for: $0) }
    }

    /// With a custom sleep, for tests.
    public init(
        session: any DeviceSession, recognizer: PromptRecognizer = PromptRecognizer(),
        sleep: @escaping @Sendable (Duration) async throws -> Void
    ) {
        self.session = session
        self.recognizer = recognizer
        self.sleep = sleep
    }

    /// Text on the Lock Screen that asks to open it, or says that it takes no passcode for a while.
    static let lockScreenPhrases = [
        "swipe up to open", "swipe up to unlock", "press home to open", "press home to unlock",
        "iphone unavailable", "ipad unavailable", "security lockout",
    ]

    public func isLocked() async throws -> Bool? {
        let tree = try await session.watchedTree()
        if showsPasscodeEntry(tree) || Self.showsLockScreen(tree) { return true }
        return Self.mayAskForPasscode(tree) ? nil : false
    }

    public func confirmsLocked() async throws -> Bool? {
        guard let lockState else { return try await isLocked() }
        if let isLocked = await lockState() { return isLocked }
        // Words this does not know, for example in another language, are no sign of an open device.
        return try await isLocked() == true ? true : nil
    }

    public func showPasscodeEntry() async throws {
        try await alone(0) { try await showEntryNow() }
    }

    private func showEntryNow() async throws {
        // Home wakes the screen; on a Face ID device the keypad then needs a swipe up.
        try await session.pressButton(.home)
        try await sleep(.milliseconds(600))
        let tree = try await session.watchedTree()
        guard !showsPasscodeEntry(tree) else { return }
        let screen = tree.frame.isEmpty ? CGRect(x: 0, y: 0, width: 390, height: 844) : tree.frame
        try await session.swipe(
            from: CGPoint(x: screen.midX, y: screen.maxY - 4), to: CGPoint(x: screen.midX, y: screen.midY),
            duration: .milliseconds(300)
        )
    }

    public func isShowingPasscodeEntry() async throws -> Bool {
        showsPasscodeEntry(try await session.watchedTree())
    }

    public func isPasscodeEntryGone() async throws -> Bool? {
        let tree = try await session.watchedTree()
        if showsPasscodeEntry(tree) { return false }
        return Self.mayAskForPasscode(tree) ? nil : true
    }

    public func type(_ passcode: Passcode, onFirstKey: @escaping @Sendable () -> Void) async throws {
        // A six-digit code is taken at its sixth digit; a longer one waits for Return.
        let isShort = passcode.isNumeric && passcode.withText { $0.count <= 6 }
        try await alone(isShort ? 6 : 20) { try await typeNow(passcode, onFirstKey: onFirstKey) }
    }

    private func typeNow(_ passcode: Passcode, onFirstKey: @Sendable () -> Void) async throws {
        let tree = try await session.watchedTree()
        // Checked again on the tree the taps use.
        guard showsPasscodeEntry(tree) else {
            throw DeviceError.operationFailed("The passcode entry went away before Tether typed.")
        }
        let keys = Self.keypadKeys(in: tree)
        guard passcode.isNumeric, !keys.isEmpty else {
            // An alphanumeric passcode: its field has the focus; Return submits it.
            try Task.checkCancellation()
            onFirstKey()
            try await Task { try await passcode.withText { try await session.typeText($0 + "\n") } }.value
            return
        }
        let points: [CGPoint]? = passcode.withText { text in
            let mapped = text.compactMap { digit in keys[digit] }
            return mapped.count == text.count ? mapped : nil
        }
        guard let points else {
            throw DeviceError.operationFailed("The keypad on screen is missing a digit.")
        }
        try Task.checkCancellation()
        onFirstKey()
        // The rest follows also when the caller is cancelled: a passcode cut short stays in the
        // device's field and spoils the next one.
        try await Task {
            for point in points {
                try await session.tap(at: point)
                try await sleep(.milliseconds(120))
            }
            // A custom-length numeric passcode waits for OK; four and six digits go on their own.
            try await sleep(.milliseconds(400))
            let after = try await session.watchedTree()
            if showsPasscodeEntry(after), let confirm = Self.confirmButton(in: after) {
                try await session.tap(at: CGPoint(x: confirm.frame.midX, y: confirm.frame.midY))
            }
        }.value
    }

    // MARK: Reading the screen

    /// A passcode keypad or field under the system's "Enter Passcode" text. A keypad without it
    /// (a phone app's dial pad) never counts.
    func showsPasscodeEntry(_ tree: UIElement) -> Bool {
        guard let prompt = recognizer.recognize(tree) else { return false }
        return prompt.kind == .passcode && prompt.matchedText
    }

    /// Whether the screen could still be a passcode entry that `showsPasscodeEntry` does not
    /// recognise: a keypad or a password field without the words, or a reading with nothing on it.
    static func mayAskForPasscode(_ tree: UIElement) -> Bool {
        tree.children.isEmpty || !keypadKeys(in: tree).isEmpty || tree.flattened().contains(where: PromptRecognizer.isSecureField)
    }

    static func showsLockScreen(_ tree: UIElement) -> Bool {
        tree.flattened().contains { element in
            let text = [element.label, element.value].compactMap { $0 }.joined(separator: " ").lowercased()
            return lockScreenPhrases.contains { text.contains($0) }
        }
    }

    /// The keypad's keys by digit: buttons whose label starts with a lone digit ("2 ABC").
    static func keypadKeys(in tree: UIElement) -> [Character: CGPoint] {
        var keys: [Character: CGPoint] = [:]
        for element in tree.flattened() where element.role == "Button" {
            guard let label = element.label?.trimmingCharacters(in: .whitespaces), let first = label.first,
                  first.isASCII, first.isNumber, label.count == 1 || label.dropFirst().first == " "
            else { continue }
            keys[first] = keys[first] ?? CGPoint(x: element.frame.midX, y: element.frame.midY)
        }
        return keys.count >= 10 ? keys : [:]
    }

    static func confirmButton(in tree: UIElement) -> UIElement? {
        tree.flattened().first { element in
            element.role == "Button" && element.isEnabled && ["OK", "Done"].contains(element.label ?? "")
        }
    }
}

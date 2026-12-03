import Foundation

/// Which keyboard shortcuts go to the device while Capture Keyboard is on. Typing always does;
/// holding Escape always releases the keyboard.
enum KeyboardCapturePolicy: String, CaseIterable, Identifiable, Sendable {
    /// Every shortcut goes to the device.
    case allShortcuts
    /// Quit, Close, Hide, Minimize and Settings stay with Tether; the rest go to the device.
    case keepAppShortcuts
    /// Shortcuts stay with the Mac; only typing goes to the device.
    case typingOnly

    static let `default` = KeyboardCapturePolicy.keepAppShortcuts

    var id: String { rawValue }

    var title: String {
        switch self {
        case .allShortcuts: "All Shortcuts"
        case .keepAppShortcuts: "All but Tether’s Window Shortcuts"
        case .typingOnly: "None"
        }
    }

    /// ⌘Q, ⌘W, ⌘H, ⌘M and ⌘, (with no other modifier).
    static let appShortcutKeys: Set<String> = ["q", "w", "h", "m", ","]

    /// Whether a key equivalent (a key pressed with ⌘ or ⌃) goes to the device. `key` is the
    /// key's character without modifiers; `otherModifiers` is true when Shift, Option or
    /// Control is held as well as ⌘.
    func sendsShortcutToDevice(key: String, command: Bool, otherModifiers: Bool) -> Bool {
        switch self {
        case .allShortcuts: true
        case .typingOnly: false
        case .keepAppShortcuts: !(command && !otherModifiers && Self.appShortcutKeys.contains(key.lowercased()))
        }
    }
}

/// How long Escape must be held to release a captured keyboard.
enum KeyboardRelease {
    static let holdDuration: Duration = .seconds(1)
}

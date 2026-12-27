import CoreGraphics
import Foundation

public enum TouchPhase: String, Sendable, Codable {
    case began
    case moved
    case ended
    case cancelled
}

/// How a caller asked for text to be put into the focused field, when not the ordinary way.
public enum TypingRoute: String, Sendable, Codable {
    /// Inserted from inside the app, on a simulator whose operator listed the app.
    case direct
    /// Replace the whole field from inside the app, without first clearing it with keys.
    case directReplace
    /// Keystrokes only.
    case keys
}

public enum KeyPhase: String, Sendable, Codable {
    case down
    case up
}

/// One finger in a multi-touch update. `finger` is 0 for the first finger, 1 for the second.
public struct TouchPoint: Hashable, Sendable, Codable {
    public var finger: Int
    public var phase: TouchPhase
    public var location: CGPoint

    public init(finger: Int = 0, phase: TouchPhase, location: CGPoint) {
        self.finger = finger
        self.phase = phase
        self.location = location
    }
}

/// Something the system does that is not a hardware button.
public enum SystemAction: String, Sendable, Codable, CaseIterable {
    case controlCenter
    case notificationCenter
    case spotlight
    case shake
    /// Flips the ring/silent setting.
    case toggleMute
}

public enum HardwareButton: String, Sendable, Codable, CaseIterable {
    /// The Home button; on Apple Watch, a press of the Digital Crown.
    case home
    /// The side or top button that locks the device. On Apple Watch, the Power usage, which
    /// dims the display to always-on.
    case lock
    case volumeUp
    case volumeDown
    case siri
    /// Two presses of Home; on Apple Watch, two presses of the crown open the app switcher.
    case appSwitcher
    /// Apple Watch side button: Control Center on a press, the power-off and Emergency SOS
    /// sheet when held.
    case side
    /// Apple Watch Ultra Action button.
    case action
}

/// A key on a USB HID keyboard (usage page 0x07). The raw value is the usage.
public struct HIDKey: RawRepresentable, Hashable, Sendable, Codable {
    public let rawValue: UInt16

    public init(rawValue: UInt16) { self.rawValue = rawValue }
    public init(_ rawValue: UInt16) { self.rawValue = rawValue }

    public static let returnKey = HIDKey(0x28)
    public static let escape = HIDKey(0x29)
    public static let deleteBackward = HIDKey(0x2A)
    public static let tab = HIDKey(0x2B)
    public static let space = HIDKey(0x2C)
    public static let home = HIDKey(0x4A)
    public static let pageUp = HIDKey(0x4B)
    public static let deleteForward = HIDKey(0x4C)
    public static let end = HIDKey(0x4D)
    public static let pageDown = HIDKey(0x4E)
    public static let rightArrow = HIDKey(0x4F)
    public static let leftArrow = HIDKey(0x50)
    public static let downArrow = HIDKey(0x51)
    public static let upArrow = HIDKey(0x52)
    public static let leftControl = HIDKey(0xE0)
    public static let leftShift = HIDKey(0xE1)
    public static let leftOption = HIDKey(0xE2)
    public static let leftCommand = HIDKey(0xE3)

    /// Looks up a key by a name an agent or a config file would use: "return", "escape",
    /// "up", "f"… Single characters resolve through the US layout, ignoring any shift.
    public init?(name: String) {
        let lowered = name.lowercased()
        if let key = Self.namedKeys[lowered] {
            self = key
        } else if lowered.count == 1, let stroke = USKeyboardLayout.keystroke(for: Character(lowered)) {
            self = stroke.key
        } else {
            return nil
        }
    }

    public static let namedKeys: [String: HIDKey] = [
        "return": .returnKey, "enter": .returnKey,
        "escape": .escape, "esc": .escape,
        "delete": .deleteBackward, "backspace": .deleteBackward,
        "forwarddelete": .deleteForward,
        "tab": .tab,
        "space": .space,
        "home": .home, "end": .end,
        "pageup": .pageUp, "pagedown": .pageDown,
        "up": .upArrow, "down": .downArrow, "left": .leftArrow, "right": .rightArrow,
    ]
}

public struct KeyModifiers: OptionSet, Hashable, Sendable, Codable {
    public let rawValue: UInt8
    public init(rawValue: UInt8) { self.rawValue = rawValue }

    public static let shift = KeyModifiers(rawValue: 1 << 0)
    public static let control = KeyModifiers(rawValue: 1 << 1)
    public static let option = KeyModifiers(rawValue: 1 << 2)
    public static let command = KeyModifiers(rawValue: 1 << 3)

    /// The modifier keys to hold, in a stable press order.
    public var keys: [HIDKey] {
        var keys: [HIDKey] = []
        if contains(.control) { keys.append(.leftControl) }
        if contains(.option) { keys.append(.leftOption) }
        if contains(.shift) { keys.append(.leftShift) }
        if contains(.command) { keys.append(.leftCommand) }
        return keys
    }
}

public struct Keystroke: Hashable, Sendable, Codable {
    public var key: HIDKey
    public var modifiers: KeyModifiers

    public init(key: HIDKey, modifiers: KeyModifiers = []) {
        self.key = key
        self.modifiers = modifiers
    }
}

/// Maps characters to keystrokes on a US ANSI keyboard.
public enum USKeyboardLayout {
    public static func keystroke(for character: Character) -> Keystroke? {
        table[character]
    }

    /// Returns nil when any character has no key on this layout (accents, emoji, CJK…).
    public static func keystrokes(for text: String) -> [Keystroke]? {
        var strokes: [Keystroke] = []
        strokes.reserveCapacity(text.count)
        for character in text {
            guard let stroke = table[character] else { return nil }
            strokes.append(stroke)
        }
        return strokes
    }

    /// How long to wait before the keystroke at `index`, so that a field has what was typed into
    /// it before a Tab leaves it or a closing Return submits it. A device takes characters in far
    /// more slowly than they can be sent (about one every 50 ms in Safari's address bar on a
    /// simulator, which submitted "re" of a longer search when Return followed at once), so the
    /// wait grows with the length of the run. A Return with more text after it is a line break:
    /// no wait.
    public static func submitPause(before index: Int, in strokes: [Keystroke]) -> Duration? {
        let submits: Set<HIDKey> = [.returnKey, .tab]
        guard index > 0, submits.contains(strokes[index].key), !submits.contains(strokes[index - 1].key),
              strokes[index].key == .tab || strokes[index...].allSatisfy({ submits.contains($0.key) })
        else { return nil }
        let run = strokes[..<index].reversed().prefix { !submits.contains($0.key) }.count
        return .milliseconds(min(max(run * 100, 500), 5000))
    }

    private static let table: [Character: Keystroke] = {
        var table: [Character: Keystroke] = [:]
        for (offset, letter) in "abcdefghijklmnopqrstuvwxyz".enumerated() {
            let key = HIDKey(UInt16(0x04 + offset))
            table[letter] = Keystroke(key: key)
            table[Character(letter.uppercased())] = Keystroke(key: key, modifiers: .shift)
        }
        for (offset, pair) in zip("1234567890", "!@#$%^&*()").enumerated() {
            let key = HIDKey(UInt16(0x1E + offset))
            table[pair.0] = Keystroke(key: key)
            table[pair.1] = Keystroke(key: key, modifiers: .shift)
        }
        let symbols: [(UInt16, Character, Character)] = [
            (0x2D, "-", "_"), (0x2E, "=", "+"), (0x2F, "[", "{"), (0x30, "]", "}"),
            (0x31, "\\", "|"), (0x33, ";", ":"), (0x34, "'", "\""), (0x35, "`", "~"),
            (0x36, ",", "<"), (0x37, ".", ">"), (0x38, "/", "?"),
        ]
        for (usage, plain, shifted) in symbols {
            table[plain] = Keystroke(key: HIDKey(usage))
            table[shifted] = Keystroke(key: HIDKey(usage), modifiers: .shift)
        }
        table[" "] = Keystroke(key: .space)
        table["\n"] = Keystroke(key: .returnKey)
        table["\t"] = Keystroke(key: .tab)
        return table
    }()
}

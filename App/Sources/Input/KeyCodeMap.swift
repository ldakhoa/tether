import AppKit
import Carbon.HIToolbox
import TetherCore

/// Maps macOS virtual key codes (kVK_*) to USB HID keyboard usages.
enum KeyCodeMap {
    static func hidKey(forKeyCode keyCode: UInt16) -> HIDKey? {
        keys[Int(keyCode)].map(HIDKey.init(rawValue:))
    }

    /// The HID key for a modifier key code seen in `flagsChanged`.
    static func modifierKey(forKeyCode keyCode: UInt16) -> HIDKey? {
        modifiers[Int(keyCode)].map(HIDKey.init(rawValue:))
    }

    private static let keys: [Int: UInt16] = [
        kVK_ANSI_A: 0x04, kVK_ANSI_B: 0x05, kVK_ANSI_C: 0x06, kVK_ANSI_D: 0x07,
        kVK_ANSI_E: 0x08, kVK_ANSI_F: 0x09, kVK_ANSI_G: 0x0A, kVK_ANSI_H: 0x0B,
        kVK_ANSI_I: 0x0C, kVK_ANSI_J: 0x0D, kVK_ANSI_K: 0x0E, kVK_ANSI_L: 0x0F,
        kVK_ANSI_M: 0x10, kVK_ANSI_N: 0x11, kVK_ANSI_O: 0x12, kVK_ANSI_P: 0x13,
        kVK_ANSI_Q: 0x14, kVK_ANSI_R: 0x15, kVK_ANSI_S: 0x16, kVK_ANSI_T: 0x17,
        kVK_ANSI_U: 0x18, kVK_ANSI_V: 0x19, kVK_ANSI_W: 0x1A, kVK_ANSI_X: 0x1B,
        kVK_ANSI_Y: 0x1C, kVK_ANSI_Z: 0x1D,

        kVK_ANSI_1: 0x1E, kVK_ANSI_2: 0x1F, kVK_ANSI_3: 0x20, kVK_ANSI_4: 0x21,
        kVK_ANSI_5: 0x22, kVK_ANSI_6: 0x23, kVK_ANSI_7: 0x24, kVK_ANSI_8: 0x25,
        kVK_ANSI_9: 0x26, kVK_ANSI_0: 0x27,

        kVK_Return: 0x28, kVK_ANSI_KeypadEnter: 0x28, kVK_Escape: 0x29,
        kVK_Delete: 0x2A, kVK_Tab: 0x2B, kVK_Space: 0x2C,

        kVK_ANSI_Minus: 0x2D, kVK_ANSI_Equal: 0x2E, kVK_ANSI_LeftBracket: 0x2F,
        kVK_ANSI_RightBracket: 0x30, kVK_ANSI_Backslash: 0x31, kVK_ANSI_Semicolon: 0x33,
        kVK_ANSI_Quote: 0x34, kVK_ANSI_Grave: 0x35, kVK_ANSI_Comma: 0x36,
        kVK_ANSI_Period: 0x37, kVK_ANSI_Slash: 0x38,

        kVK_Home: 0x4A, kVK_PageUp: 0x4B, kVK_ForwardDelete: 0x4C, kVK_End: 0x4D,
        kVK_PageDown: 0x4E, kVK_RightArrow: 0x4F, kVK_LeftArrow: 0x50,
        kVK_DownArrow: 0x51, kVK_UpArrow: 0x52,
    ].reduce(into: [:]) { $0[$1.key] = $1.value }

    private static let modifiers: [Int: UInt16] = [
        kVK_CapsLock: 0x39,
        kVK_Control: 0xE0, kVK_Shift: 0xE1, kVK_Option: 0xE2, kVK_Command: 0xE3,
        kVK_RightControl: 0xE4, kVK_RightShift: 0xE5, kVK_RightOption: 0xE6, kVK_RightCommand: 0xE7,
    ]
}

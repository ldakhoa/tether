import Carbon.HIToolbox
import Testing
import TetherCore
@testable import Tether

struct KeyCodeMapTests {
    private func usage(_ keyCode: Int) -> UInt16? {
        KeyCodeMap.hidKey(forKeyCode: UInt16(keyCode))?.rawValue
    }

    @Test func lettersAndDigits() {
        #expect(usage(kVK_ANSI_A) == 0x04)
        #expect(usage(kVK_ANSI_S) == 0x16)
        #expect(usage(kVK_ANSI_Z) == 0x1D)
        #expect(usage(kVK_ANSI_1) == 0x1E)
        #expect(usage(kVK_ANSI_9) == 0x26)
        #expect(usage(kVK_ANSI_0) == 0x27)
    }

    @Test func controlKeysAndArrows() {
        #expect(usage(kVK_Return) == HIDKey.returnKey.rawValue)
        #expect(usage(kVK_Delete) == HIDKey.deleteBackward.rawValue)
        #expect(usage(kVK_ForwardDelete) == HIDKey.deleteForward.rawValue)
        #expect(usage(kVK_Tab) == HIDKey.tab.rawValue)
        #expect(usage(kVK_Escape) == HIDKey.escape.rawValue)
        #expect(usage(kVK_Space) == HIDKey.space.rawValue)
        #expect(usage(kVK_LeftArrow) == HIDKey.leftArrow.rawValue)
        #expect(usage(kVK_RightArrow) == HIDKey.rightArrow.rawValue)
        #expect(usage(kVK_UpArrow) == HIDKey.upArrow.rawValue)
        #expect(usage(kVK_DownArrow) == HIDKey.downArrow.rawValue)
    }

    /// Every printable key agrees with TetherCore's US layout, which the device uses for typing.
    @Test func printableKeysMatchTheUSLayout() throws {
        let keys: [(Int, Character)] = [
            (kVK_ANSI_A, "a"), (kVK_ANSI_M, "m"), (kVK_ANSI_Q, "q"), (kVK_ANSI_5, "5"),
            (kVK_ANSI_Minus, "-"), (kVK_ANSI_Equal, "="), (kVK_ANSI_LeftBracket, "["),
            (kVK_ANSI_RightBracket, "]"), (kVK_ANSI_Backslash, "\\"), (kVK_ANSI_Semicolon, ";"),
            (kVK_ANSI_Quote, "'"), (kVK_ANSI_Grave, "`"), (kVK_ANSI_Comma, ","),
            (kVK_ANSI_Period, "."), (kVK_ANSI_Slash, "/"),
        ]
        for (keyCode, character) in keys {
            let expected = try #require(USKeyboardLayout.keystroke(for: character)).key
            #expect(KeyCodeMap.hidKey(forKeyCode: UInt16(keyCode)) == expected, "key \(character)")
        }
    }

    @Test func modifiers() {
        #expect(KeyCodeMap.modifierKey(forKeyCode: UInt16(kVK_Shift)) == .leftShift)
        #expect(KeyCodeMap.modifierKey(forKeyCode: UInt16(kVK_Command)) == .leftCommand)
        #expect(KeyCodeMap.modifierKey(forKeyCode: UInt16(kVK_Option)) == .leftOption)
        #expect(KeyCodeMap.modifierKey(forKeyCode: UInt16(kVK_Control)) == .leftControl)
        #expect(KeyCodeMap.modifierKey(forKeyCode: UInt16(kVK_RightShift))?.rawValue == 0xE5)
        #expect(KeyCodeMap.modifierKey(forKeyCode: UInt16(kVK_ANSI_A)) == nil)
    }

    @Test func unmappedKeysReturnNil() {
        #expect(KeyCodeMap.hidKey(forKeyCode: UInt16(kVK_F5)) == nil)
        #expect(KeyCodeMap.hidKey(forKeyCode: UInt16(kVK_Shift)) == nil)
    }
}

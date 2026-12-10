import Testing
import TetherCore

@Suite struct EmulatorEventTests {
    @Test(arguments: ["1", "5550100", "+15550100", "123456789012345"])
    func aPlainPhoneNumberIsTaken(_ number: String) {
        #expect(EmulatorEvent.isPhoneNumber(number))
    }

    @Test(arguments: [
        "", "+", "1234567890123456", "555-0100", "555 0100", "*100#", "55#50", "1+5550100", "++1", "5550100\nkill",
        "５５５",
    ])
    func anythingElseIsNot(_ number: String) {
        #expect(!EmulatorEvent.isPhoneNumber(number))
        #expect(!EmulatorEvent.incomingCall(number: number).isValid)
    }

    @Test func aFingerIsNumberedFromOneToTen() {
        for finger in [1, 5, 10] { #expect(EmulatorEvent.fingerprintTouch(finger: finger).isValid) }
        for finger in [-1, 0, 11] { #expect(!EmulatorEvent.fingerprintTouch(finger: finger).isValid) }
    }

    @Test func aMessageIsShortPlainText() {
        #expect(EmulatorEvent.isMessageText("Your code is 123456.\nIt expires soon. \\ ü 日本 😀"))
        #expect(EmulatorEvent.isMessageText(String(repeating: "a", count: 500)))
        #expect(EmulatorEvent.isMessageText(String(repeating: "😀", count: 250)))
        #expect(!EmulatorEvent.isMessageText(String(repeating: "a", count: 501)))
        #expect(!EmulatorEvent.isMessageText(String(repeating: "😀", count: 251)))
        for text in ["", "a\rb", "a\r\nb", "a\tb", "a\u{0}b", "a\u{1b}b"] {
            #expect(!EmulatorEvent.isMessageText(text), "\(text.debugDescription)")
        }
        #expect(!EmulatorEvent.incomingSMS(number: "5550100", text: "").isValid)
    }
}

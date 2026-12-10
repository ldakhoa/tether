import Testing
import TetherCore

@testable import TetherAndroid

@Suite struct EmulatorEventCommandTests {
    @Test func aCallAndItsEndAreGsmCommands() {
        #expect(EmulatorConsoleCommands.event(.incomingCall(number: "5550100")) == "gsm call 5550100")
        #expect(EmulatorConsoleCommands.event(.endCall(number: "+15550100")) == "gsm cancel +15550100")
    }

    @Test func aFingerTouchesTheSensorAndIsLifted() {
        #expect(EmulatorConsoleCommands.event(.fingerprintTouch(finger: 1)) == "finger touch 1")
        #expect(EmulatorConsoleCommands.event(.fingerprintTouch(finger: 10)) == "finger touch 10")
        #expect(EmulatorConsoleCommands.liftFinger == "finger remove")
    }

    @Test func aMessageStaysOnOneLine() {
        #expect(
            EmulatorConsoleCommands.event(.incomingSMS(number: "5550100", text: "Code 123456\nC:\\temp  ü 日本"))
                == #"sms send 5550100 Code 123456\nC:\\temp  ü 日本"#)
        // The console keeps only the low half of a character beyond the first plane unless it
        // arrives as its two UTF-16 units.
        #expect(
            EmulatorConsoleCommands.event(.incomingSMS(number: "5550100", text: "hi 😀"))
                == #"sms send 5550100 hi \ud83d\ude00"#)
        // A typed "\n" is two characters of the message, not a newline.
        #expect(EmulatorConsoleCommands.event(.incomingSMS(number: "5550100", text: #"a\nb"#)) == #"sms send 5550100 a\\nb"#)
    }

    @Test func theLongestMessageFitsOnALineOfTheConsole() {
        for text in [String(repeating: "😀", count: 250), String(repeating: "\\", count: 500), String(repeating: "あ", count: 500)] {
            let command = EmulatorConsoleCommands.event(.incomingSMS(number: "+123456789012345", text: text))
            #expect((command?.utf8.count ?? .max) < 4096)
        }
    }

    @Test(arguments: [
        EmulatorEvent.incomingCall(number: "5550100\r\nkill"),
        .endCall(number: ""),
        .incomingSMS(number: "5550100", text: "a\r\nkill"),
        .incomingSMS(number: "5550100 kill", text: "a"),
        .incomingSMS(number: "5550100", text: String(repeating: "a", count: 501)),
        .fingerprintTouch(finger: 0),
        .fingerprintTouch(finger: 11),
    ])
    func nothingOutsideTheLimitsBecomesACommand(_ event: EmulatorEvent) {
        #expect(EmulatorConsoleCommands.event(event) == nil)
    }
}

import Testing
import TetherCore

@testable import TetherAndroid

struct AndroidTypingTests {
    let headless = AndroidTyping(
        hasController: true, injectsKeys: false, hasAgent: false, hasPasteHelper: true, sharesClipboard: false)
    let windowed = AndroidTyping(
        hasController: true, injectsKeys: false, hasAgent: false, hasPasteHelper: true, sharesClipboard: true)

    @Test func aHeadlessEmulatorPastesWhatItsKeysCannotType() throws {
        #expect(try headless.route(for: "hello") == .emulatorKeys)
        #expect(try headless.route(for: "Xin chào 👋") == .pasteHelper)
        #expect(try headless.route(for: String(repeating: "é", count: 40_000)) == .emulatorClipboard)
        // More than its keyboard takes in one burst, and more than `input` types in a few seconds.
        #expect(try headless.route(for: "someone@example.com") == .input)
        #expect(try headless.route(for: String(repeating: "a", count: 300)) == .emulatorClipboard)
        var keyboardless = headless
        keyboardless.injectsKeys = true
        #expect(try keyboardless.route(for: String(repeating: "a", count: 300)) == .emulatorClipboard)
    }

    @Test func anEmulatorWithAWindowTypesAndNeverUsesItsClipboard() throws {
        #expect(try windowed.route(for: "hello") == .emulatorKeys)
        #expect(try windowed.route(for: "two\nlines") == .input)
        #expect(try windowed.route(for: String(repeating: "a", count: 300)) == .input)
        var keyboardless = windowed
        keyboardless.injectsKeys = true
        // Long text that a headless one would paste is typed.
        #expect(try keyboardless.route(for: String(repeating: "a", count: 300)) == .input)
        for text in ["Xin chào", "👋", "tab\there", String(repeating: "é", count: 40_000)] {
            #expect(throws: DeviceError.operationFailed(AndroidTyping.sharedClipboard)) {
                try windowed.route(for: text)
            }
        }
    }

    @Test func theRefusalSaysWhyAndWhatTakesAnyText() {
        #expect(AndroidTyping.sharedClipboard.contains("shares its clipboard with this Mac's"))
        #expect(AndroidTyping.sharedClipboard.contains("An emulator that Tether starts has no window"))
    }

    @Test func aRealDeviceTypesThroughItsAgent() throws {
        let real = AndroidTyping(
            hasController: false, injectsKeys: false, hasAgent: true, hasPasteHelper: true, sharesClipboard: false)
        #expect(try real.route(for: "Xin chào") == .agent)
        let bare = AndroidTyping(
            hasController: false, injectsKeys: false, hasAgent: false, hasPasteHelper: false, sharesClipboard: false)
        #expect(try bare.route(for: "hello") == .input)
    }
}

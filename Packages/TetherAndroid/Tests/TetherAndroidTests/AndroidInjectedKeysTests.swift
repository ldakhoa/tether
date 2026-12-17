import Foundation
import Synchronization
import Testing
import TetherCore
@testable import TetherAndroid

/// Records the shell commands a device would run.
private final class RecordingAdb: AdbTransport {
    private let log = Mutex<[String]>([])

    var commands: [String] { log.withLock { $0 } }
    var isClosed: Bool { false }
    func close() {}

    func shell(_ command: String, timeout: Duration) async throws -> ShellResult {
        log.withLock { $0.append(command) }
        return ShellResult(standardOutput: Data(), standardError: Data(), exitStatus: 0)
    }

    func open(
        _ service: String,
        onData: @escaping @Sendable (Data) -> Void,
        onClose: @escaping @Sendable ((any Error)?) -> Void
    ) async throws -> any AdbStreamHandle {
        throw DeviceError.unsupported("streams")
    }
    func exec(_ command: String, input: Data?, timeout: Duration) async throws -> Data { Data() }
    func reverse(remote: String, local: String) async throws {}
    func killReverse(remote: String) async throws {}
}

struct AndroidInjectedKeysTests {
    @Test func onlyAConfigurationThatSaysSoLacksAKeyboard() {
        #expect(!AndroidInjectedKeys.hardwareKeyboard(in: ["hw.keyboard": "false"]))
        #expect(!AndroidInjectedKeys.hardwareKeyboard(in: ["hw.keyboard": "no"]))
        #expect(AndroidInjectedKeys.hardwareKeyboard(in: ["hw.keyboard": "true"]))
        #expect(AndroidInjectedKeys.hardwareKeyboard(in: ["hw.keyboard": "yes"]))
        #expect(AndroidInjectedKeys.hardwareKeyboard(in: [:]))
    }

    @Test func aKeyIsTypedOnceAndReleasingItAddsNothing() async throws {
        let adb = RecordingAdb()
        let keys = AndroidInjectedKeys()
        try await keys.send(67, phase: .down, over: adb)
        try await keys.send(67, phase: .up, over: adb)
        #expect(adb.commands == ["input keyevent 67"])
    }

    @Test func aKeyGoesDownWithTheModifiersThatAreHeld() async throws {
        let adb = RecordingAdb()
        let keys = AndroidInjectedKeys()
        // Control and Shift, then Z: the order `press(_:)` sends a keystroke in.
        try await keys.send(113, phase: .down, over: adb)
        try await keys.send(59, phase: .down, over: adb)
        try await keys.send(54, phase: .down, over: adb)
        try await keys.send(54, phase: .up, over: adb)
        try await keys.send(59, phase: .up, over: adb)
        try await keys.send(113, phase: .up, over: adb)
        try await keys.send(54, phase: .down, over: adb)
        #expect(adb.commands == ["input keycombination 113 59 54", "input keyevent 54"])
    }

    @Test func textKeepsAPercentSignFollowedByAnS() {
        #expect(AndroidInjectedKeys.textCommands("two words") == ["input text 'two%swords'"])
        #expect(AndroidInjectedKeys.textCommands("100%sure") == ["input text '100%'", "input text 'sure'"])
        #expect(AndroidInjectedKeys.textCommands("%s") == ["input text '%'", "input text 's'"])
        #expect(AndroidInjectedKeys.textCommands("50% off") == ["input text '50%%soff'"])
        #expect(AndroidInjectedKeys.textCommands("") == [])
        // Quoted for the shell and not escaped besides, so no backslash is typed.
        #expect(AndroidInjectedKeys.textCommands(#"it's "a" & $b"#) == [#"input text 'it'\''s%s"a"%s&%s$b'"#])
        let long = String(repeating: "a", count: AndroidInjectedKeys.textCommandLength + 3)
        #expect(AndroidInjectedKeys.textCommands(long[...]).map(\.count) == [
            "input text ''".count + AndroidInjectedKeys.textCommandLength, "input text 'aaa'".count,
        ])
    }

    @Test func longTextIsPastedRatherThanTyped() {
        #expect(!AndroidSession.pastesWholeText(bytes: 200, injectsKeys: true))
        #expect(AndroidSession.pastesWholeText(bytes: 201, injectsKeys: true))
        #expect(!AndroidSession.pastesWholeText(bytes: 64 * 1024, injectsKeys: false))
        #expect(AndroidSession.pastesWholeText(bytes: 64 * 1024 + 1, injectsKeys: false))
    }
}

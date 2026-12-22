import Foundation
import Synchronization
import Testing
import TetherCore
@testable import TetherAndroid

/// A device whose `input` command answers with a fixed exit status and message.
private final class AnsweringAdb: AdbTransport {
    private let log = Mutex<[String]>([])
    private let exitStatus: Int32
    private let message: String

    init(exitStatus: Int32, message: String) {
        self.exitStatus = exitStatus
        self.message = message
    }

    var commands: [String] { log.withLock { $0 } }
    var isClosed: Bool { false }
    func close() {}

    func shell(_ command: String, timeout: Duration) async throws -> ShellResult {
        log.withLock { $0.append(command) }
        return ShellResult(standardOutput: Data(), standardError: Data(message.utf8), exitStatus: exitStatus)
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

struct AndroidInjectedKeysDeviceLimitTests {
    /// A device that cannot press a chord says so as a failure of the device, and the key is not
    /// retried with the modifiers dropped.
    @Test func aDeviceThatCannotPressAChordFailsInsteadOfTypingTheBareKey() async throws {
        let adb = AnsweringAdb(exitStatus: 255, message: "Error: Unknown command: keycombination")
        let keys = AndroidInjectedKeys()
        try await keys.send(113, phase: .down, over: adb)
        do {
            try await keys.send(29, phase: .down, over: adb)
            Issue.record("A refused chord was reported as pressed.")
        } catch let error as DeviceError {
            let text = String(describing: error)
            #expect(text.contains("pressing a key"))
            #expect(text.contains("keycombination"))
        }
        #expect(adb.commands == ["input keycombination 113 29"])
    }

    /// Characters the device's shell would read are typed as written, inside one pair of quotes.
    @Test func punctuationTheShellReadsIsTypedAsWritten() {
        for text in ["a?b", "[x]", "{y}", "{[?]}", "a*b", "a;b|c", "<in>", "(a)", "~tilde", "#hash", #"back\slash"#, "`tick`"] {
            #expect(AndroidInjectedKeys.textCommands(text[...]) == ["input text '\(text)'"], "\(text)")
        }
        #expect(AndroidInjectedKeys.textCommands("a ? [b] {c}") == ["input text 'a%s?%s[b]%s{c}'"])
        // A quote never ends the quoting early, so what follows it is not run as a command.
        #expect(AndroidInjectedKeys.textCommands("x'; reboot; '") == [#"input text 'x'\'';%sreboot;%s'\'''"#])
    }
}

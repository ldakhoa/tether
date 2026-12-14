import Foundation
import Synchronization
import Testing
import TetherCore

@testable import TetherSimulator

struct SimulatorPasteboardTests {
    @Test(arguments: [true, false])
    func verifiesUnicodeBytesBeforeAnOptionalCommandV(insert: Bool) async throws {
        let text = "👩🏽‍💻 日本語 cafe\u{301}\n"
        let bytes = Data(text.utf8)
        let operations = Mutex([String]())
        let pasteboard = SimulatorPasteboard(udid: "test-device") { arguments, input in
            let action = arguments[3]
            #expect(arguments == ["devicectl", "device", "pasteboard", action, "--device", "test-device", "--timeout", "10", "--quiet"])
            #expect(input == (action == "copy" ? bytes : nil))
            operations.withLock { $0.append(action) }
            return ProcessOutput(status: 0, standardOutputData: action == "paste" ? bytes : Data(), standardError: "")
        }
        try await pasteboard.paste(text, insert: insert) { stroke in
            #expect(stroke.key == HIDKey(name: "v"))
            #expect(stroke.modifiers == .command)
            operations.withLock { $0.append("key") }
        }
        #expect(operations.withLock { $0 } == (insert ? ["copy", "paste", "key"] : ["copy", "paste"]))
    }

    @Test func comparesRawBytesEvenIfTheyDecodeToTheSameString() async {
        let pasteboard = SimulatorPasteboard(udid: "test-device") { arguments, _ in
            ProcessOutput(status: 0, standardOutputData: arguments[3] == "paste" ? Data([0xff]) : Data(), standardError: "")
        }
        await #expect(throws: DeviceError.operationFailed("Simulator pasteboard verification failed because the readback bytes differ from the copied text.")) {
            try await pasteboard.paste("\u{FFFD}", insert: true) { _ in Issue.record("Unverified text was inserted.") }
        }
    }

    @Test(arguments: ["copy", "paste"])
    func failedCommandsReportWhichStageFailed(action: String) async {
        let calls = Mutex([String]())
        let pasteboard = SimulatorPasteboard(udid: "test-device") { arguments, _ in
            let current = arguments[3]
            calls.withLock { $0.append(current) }
            return ProcessOutput(status: current == action ? 1 : 0, standardOutput: "", standardError: "Device unavailable.")
        }
        let operation = action == "copy" ? "copy text to" : "read text back from"
        await #expect(throws: DeviceError.operationFailed("Could not \(operation) the simulator pasteboard: Device unavailable.")) {
            try await pasteboard.paste("test", insert: true) { _ in Issue.record("Unverified text was inserted.") }
        }
        #expect(calls.withLock { $0 } == (action == "copy" ? ["copy"] : ["copy", "paste"]))
    }

    @Test func enforcesTheLimitInUTF8BytesBeforeCopying() async throws {
        let text = String(repeating: "🙂", count: 65_536)
        let bytes = Data(text.utf8)
        let calls = Mutex([String]())
        let pasteboard = SimulatorPasteboard(udid: "test-device") { arguments, input in
            let action = arguments[3]
            calls.withLock { $0.append(action) }
            if action == "copy" { #expect(input?.count == 256 * 1024) }
            return ProcessOutput(status: 0, standardOutputData: action == "paste" ? bytes : Data(), standardError: "")
        }
        try await pasteboard.paste(text, insert: false) { _ in Issue.record("The caller requested staging only.") }
        await #expect(throws: DeviceError.operationFailed("Simulator pasteboard text is limited to 256 KiB of UTF-8.")) {
            try await pasteboard.paste(text + "a", insert: false) { _ in Issue.record("Oversized text was inserted.") }
        }
        #expect(calls.withLock { $0 } == ["copy", "paste"])
    }

    @Test func readsTextAndTreatsNoOutputAsAnEmptyPasteboard() async throws {
        let output = Mutex(Data("こんにちは\n".utf8))
        let pasteboard = SimulatorPasteboard(udid: "test-device") { arguments, input in
            #expect(arguments == ["devicectl", "device", "pasteboard", "paste", "--device", "test-device", "--timeout", "10", "--quiet"])
            #expect(input == nil)
            return ProcessOutput(status: 0, standardOutputData: output.withLock { $0 }, standardError: "")
        }
        #expect(try await pasteboard.readPasteboard() == "こんにちは\n")
        output.withLock { $0 = Data() }
        #expect(try await pasteboard.readPasteboard() == nil)
    }

    @Test func subprocessPreservesStandardInputAndOutputBytes() async throws {
        let bytes = Data(repeating: 0xff, count: 256 * 1024)
        let output = try await Subprocess.run(URL(filePath: "/bin/cat"), arguments: [], standardInput: bytes)
        #expect(output.succeeded)
        #expect(output.standardOutputData == bytes)
    }

    @Test func subprocessHandlesAChildThatExitsBeforeReadingInput() async throws {
        let output = try await Subprocess.run(URL(filePath: "/usr/bin/false"), arguments: [], standardInput: Data(count: 256 * 1024))
        #expect(output.status == 1)
    }
}

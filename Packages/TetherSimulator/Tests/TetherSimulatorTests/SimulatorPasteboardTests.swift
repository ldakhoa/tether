import Foundation
import Synchronization
import Testing
import TetherCore

@testable import TetherSimulator

struct SimulatorPasteboardTests {
    private static let frame = CGRect(x: 10, y: 20, width: 100, height: 30)
    private static let field = PasteField(display: 1, pid: 42, identifier: "private-field", frame: frame, value: "private-value")

    private func board(_ text: String) -> SimulatorPasteboard {
        SimulatorPasteboard(udid: "fake") { _, _ in
            ProcessOutput(status: 0, standardOutputData: Data(text.utf8), standardError: "")
        }
    }

    @Test func ignoresUnverifiedAmbiguousAndPlaceholderValues() {
        var scan = PasteField.Scan()
        scan.focused(display: 1, pid: 42, identifier: "code", frame: Self.frame, verified: false, value: "secret", placeholder: nil)
        #expect(scan.field == nil)
        scan.focused(display: 1, pid: 42, identifier: "name", frame: Self.frame, verified: true, value: nil, placeholder: nil)
        #expect(scan.field == nil)
        var empty = PasteField.Scan()
        empty.focused(display: 1, pid: 42, identifier: "name", frame: Self.frame, verified: true, value: nil, placeholder: "Name")
        #expect(empty.field?.value == "")
        var ambiguous = PasteField.Scan()
        ambiguous.focused(display: 1, pid: 42, identifier: "name", frame: Self.frame, verified: true, value: "Name", placeholder: "Name")
        #expect(ambiguous.field == nil)
    }

    @Test func unchangedTypedCodeReportsNoContentsAndNeverRetries() async {
        let sends = Mutex(0)
        let reads = Mutex(0)
        await #expect(throws: DeviceError.operationFailed("The focused field did not change after typing. Check the field before trying again.")) {
            try await PasteField.checkTyping("123456", focusedField: {
                reads.withLock { $0 += 1 }
                return Self.field
            }, delays: [.zero, .zero]) { sends.withLock { $0 += 1 } }
        }
        #expect(sends.withLock { $0 } == 1)
        #expect(reads.withLock { $0 } == 3)
    }

    @Test(arguments: [0, 1, 2])
    func missingSnapshotDoesNotHideARefusedEdit(missing: Int) async {
        let reads = Mutex([TimeInterval]())
        let sends = Mutex(0)
        await #expect(throws: DeviceError.operationFailed(PasteField.typingWarning)) {
            try await PasteField.checkTyping("0000", focusedField: {
                await PasteField.read { timeout in
                    let index = reads.withLock { times in
                        times.append(timeout)
                        return times.count - 1
                    }
                    if index == missing { return nil }
                    var scan = PasteField.Scan()
                    scan.focused(display: 1, pid: 42, identifier: "code", frame: Self.frame, verified: true, value: nil, placeholder: nil)
                    return scan
                }
            }, delays: [.zero, .zero]) { sends.withLock { $0 += 1 } }
        }
        var expected = [0.25, 0.25, 0.25]
        expected.insert(1, at: missing + 1)
        #expect(reads.withLock { $0 } == expected)
        #expect(sends.withLock { $0 } == 1)
    }

    @Test func completeScansAndCancellationStopFurtherReads() async {
        let reads = Mutex(0)
        let unfocused = await PasteField.read { _ in
            reads.withLock { $0 += 1 }
            return PasteField.Scan()
        }
        #expect(unfocused == nil)
        #expect(reads.withLock { $0 } == 1)
        let cancelled = Task {
            await PasteField.read { _ in
                reads.withLock { $0 += 1 }
                withUnsafeCurrentTask { $0?.cancel() }
                return nil
            }
        }
        #expect(await cancelled.value == nil)
        #expect(reads.withLock { $0 } == 2)
        let missing = await PasteField.read { _ in
            reads.withLock { $0 += 1 }
            return nil
        }
        #expect(missing == nil)
        #expect(reads.withLock { $0 } == 4)
    }

    @Test func typingChecksSkipSingleKeysSubmitNavigationAndLargeInput() async throws {
        for text in ["", "a", "x\ny", "ok\r", "name\tcode", String(repeating: "a", count: 4097)] {
            let sends = Mutex(0)
            try await PasteField.checkTyping(text, focusedField: {
                Issue.record("Unexpected accessibility read")
                return nil
            }) { sends.withLock { $0 += 1 } }
            #expect(sends.withLock { $0 } == 1)
        }
    }

    @Test func typingAcceptsChangedOrUncertainFields() async throws {
        let changed = PasteField(display: 1, pid: 42, identifier: Self.field.identifier, frame: Self.frame, value: "123-456")
        for after in [changed, nil] {
            let sends = Mutex(0)
            try await PasteField.checkTyping("123456", focusedField: {
                sends.withLock { $0 } == 0 ? Self.field : after
            }) { sends.withLock { $0 += 1 } }
            #expect(sends.withLock { $0 } == 1)
        }
        try await PasteField.checkTyping("value", focusedField: { Self.field }) {}
        try await PasteField.checkTyping("123456", focusedField: { nil }) {}
    }

    @Test func typingCancelledWhileReadingNeverDispatchesAndInputErrorsPropagate() async {
        let task = Task {
            try await PasteField.checkTyping("123456", focusedField: {
                withUnsafeCurrentTask { $0?.cancel() }
                return Self.field
            }) { Issue.record("Typed after cancellation") }
        }
        await #expect(throws: CancellationError.self) { try await task.value }
        await #expect(throws: DeviceError.operationFailed("Keyboard unavailable")) {
            try await PasteField.checkTyping("123456", focusedField: { Self.field }) {
                throw DeviceError.operationFailed("Keyboard unavailable")
            }
        }
    }

    @Test func unchangedFieldReportsOnlyStaticTextAndNeverRetries() async {
        let presses = Mutex(0)
        let reads = Mutex(0)
        await #expect(throws: DeviceError.operationFailed("The focused field did not change after Paste. Check the field before trying again.")) {
            try await board("秘密").paste("秘密", insert: true, focusedField: {
                reads.withLock { $0 += 1 }
                return Self.field
            }, delays: [.zero, .zero]) { _ in presses.withLock { $0 += 1 } }
        }
        #expect(presses.withLock { $0 } == 1)
        #expect(reads.withLock { $0 } == 3)
    }

    @Test(arguments: [1, 2])
    func acceptsImmediateOrDelayedChanges(unchanged: Int) async throws {
        let reads = Mutex(0)
        try await board("新").paste("新", insert: true, focusedField: {
            let count = reads.withLock { $0 += 1; return $0 }
            if count <= unchanged { return Self.field }
            return PasteField(display: 1, pid: 42, identifier: Self.field.identifier, frame: Self.frame, value: "新")
        }, delays: [.zero, .zero]) { _ in }
        #expect(reads.withLock { $0 } == unchanged + 1)
    }

    @Test func lostFocusNewProcessOrReplacementIsNotARefusal() async throws {
        let other = PasteField(display: 1, pid: 43, identifier: Self.field.identifier, frame: Self.frame, value: Self.field.value)
        for next in [nil, other] {
            let pressed = Mutex(false)
            try await board("新").paste("新", insert: true, focusedField: {
                pressed.withLock { $0 } ? next : Self.field
            }) { _ in pressed.withLock { $0 = true } }
        }
        try await board("value").paste("value", insert: true, focusedField: { Self.field }) { _ in }
    }

    @Test func skipsObservationForClipboardWritesEmptyOrLargePastes() async throws {
        for (text, insert) in [("秘密", false), ("", true), (String(repeating: "a", count: 4097), true)] {
            try await board(text).paste(text, insert: insert, focusedField: {
                Issue.record("Unexpected accessibility read")
                return nil
            }) { _ in #expect(insert) }
        }
    }

    @Test func cancellationBeforeDispatchAndKeyFailurePropagate() async {
        let pasteboard = board("新")
        let task = Task {
            try await pasteboard.paste("新", insert: true, focusedField: {
                withUnsafeCurrentTask { $0?.cancel() }
                return Self.field
            }) { _ in Issue.record("Dispatched after cancellation") }
        }
        await #expect(throws: CancellationError.self) { try await task.value }
        await #expect(throws: DeviceError.operationFailed("Keyboard unavailable")) {
            try await pasteboard.paste("新", insert: true, focusedField: { Self.field }) { _ in
                throw DeviceError.operationFailed("Keyboard unavailable")
            }
        }
    }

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

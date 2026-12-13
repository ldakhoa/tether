import Foundation
import Synchronization
import Testing

@testable import TetherCore

struct ClipboardCopyTests {
    /// A clipboard that shows each of `values` in turn, the last one from then on.
    private final class Clipboard: Sendable {
        private let state: Mutex<(values: [String], reads: Int, pressed: Int)>

        init(_ values: [String]) { state = Mutex((values, 0, 0)) }

        func read() -> (mark: String, text: String) {
            state.withLock { state in
                let value = state.values[min(state.reads, state.values.count - 1)]
                state.reads += 1
                return (value, value)
            }
        }

        func press() { state.withLock { $0.pressed += 1 } }

        var pressed: Int { state.withLock { $0.pressed } }
        var reads: Int { state.withLock { $0.reads } }
    }

    private func copy(_ clipboard: Clipboard, wait: Duration = .seconds(2)) async throws -> String? {
        try await ClipboardCopy.run(
            read: { clipboard.read() }, press: { clipboard.press() }, wait: wait, interval: .milliseconds(5))
    }

    @Test func returnsWhatTheKeyPutOnTheClipboard() async throws {
        let clipboard = Clipboard(["before", "before", "after"])
        #expect(try await copy(clipboard) == "after")
        #expect(clipboard.pressed == 1)
    }

    @Test func neverReturnsWhatWasThereBeforeTheKey() async throws {
        let clipboard = Clipboard(["secret from before"])
        #expect(try await copy(clipboard, wait: .milliseconds(40)) == nil)
        #expect(clipboard.pressed == 1)
        #expect(clipboard.reads >= 2)
    }

    @Test func takesTheFirstChangeWhenItChangesTwice() async throws {
        #expect(try await copy(Clipboard(["before", "first", "second"])) == "first")
    }

    @Test func anEmptiedClipboardIsNothingCopied() async throws {
        #expect(try await copy(Clipboard(["before", ""])) == nil)
    }

    @Test func aCountOfChangesTellsTheSameTextCopiedAgain() async throws {
        let reads = Mutex(0)
        let copied = try await ClipboardCopy.run(
            read: { reads.withLock { $0 += 1; return (mark: $0 > 1 ? 2 : 1, text: "same") } }, press: {},
            interval: .milliseconds(5))
        #expect(copied == "same")
    }

    @Test func pressesNothingWhenTheClipboardCannotBeRead() async throws {
        let pressed = Mutex(false)
        await #expect(throws: DeviceError.operationFailed("gone")) {
            _ = try await ClipboardCopy.run(
                read: { () -> (mark: String, text: String) in throw DeviceError.operationFailed("gone") },
                press: { pressed.withLock { $0 = true } })
        }
        #expect(!pressed.withLock { $0 })
    }

    @Test func passesOnTheDevicesFailureAfterTheKey() async throws {
        let reads = Mutex(0)
        await #expect(throws: DeviceError.operationFailed("gone")) {
            _ = try await ClipboardCopy.run(
                read: {
                    let count = reads.withLock { $0 += 1; return $0 }
                    guard count == 1 else { throw DeviceError.operationFailed("gone") }
                    return (mark: "before", text: "before")
                }, press: {}, interval: .milliseconds(5))
        }
        await #expect(throws: DeviceError.operationFailed("no key")) {
            _ = try await ClipboardCopy.run(
                read: { (mark: "", text: "") }, press: { throw DeviceError.operationFailed("no key") })
        }
    }

    @Test func stopsWhenTheCallerLeaves() async throws {
        let clipboard = Clipboard(["before"])
        let call = Task { try await copy(clipboard, wait: .seconds(30)) }
        while clipboard.reads < 3 { try await Task.sleep(for: .milliseconds(2)) }
        call.cancel()
        await #expect(throws: CancellationError.self) { _ = try await call.value }
    }
}

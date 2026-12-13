import Foundation
import Synchronization
import Testing
import TetherCore

@testable import TetherAndroid

struct AndroidClipboardTests {
    /// An emulator's clipboard: its text, and what has been written to it from the Mac.
    private final class Clipboard: Sendable {
        private let state: Mutex<(text: String, writes: [String])>

        init(_ text: String) { state = Mutex((text, [])) }

        var text: String { state.withLock { $0.text } }
        var writes: [String] { state.withLock { $0.writes } }
        /// What Copy on the device does.
        func deviceCopies(_ text: String) { state.withLock { $0.text = text } }

        func copy(mayEmpty: Bool = true, putsBack: Bool = true) -> EmulatorCopy {
            EmulatorCopy(
                read: { self.text },
                write: { text in
                    self.state.withLock {
                        $0.text = text
                        $0.writes.append(text)
                    }
                },
                mayEmpty: mayEmpty, putsBack: putsBack)
        }
    }

    private let wait = Duration.milliseconds(30)
    private let interval = Duration.milliseconds(5)

    @Test func readsTheTextOfAClipDataMessage() {
        let message = EmulatorController.clipboardRequest("Xin chào 👋")
        #expect(EmulatorController.clipboardText(message) == "Xin chào 👋")
        #expect(EmulatorController.clipboardText(Data()).isEmpty)
    }

    @Test func theSameTextCopiedAgainIsReturned() async throws {
        let clipboard = Clipboard("same")
        let copied = try await clipboard.copy().run(wait: wait, interval: interval) { clipboard.deviceCopies("same") }
        #expect(copied == "same")
        #expect(clipboard.writes == [""])
    }

    @Test func anEmptyClipboardIsCopiedToWithoutBeingWritten() async throws {
        let clipboard = Clipboard("")
        let copied = try await clipboard.copy().run(wait: wait, interval: interval) { clipboard.deviceCopies("new") }
        #expect(copied == "new")
        #expect(clipboard.writes.isEmpty)
    }

    @Test func whenNothingIsCopiedTheOldTextIsPutBackAndNotReturned() async throws {
        let clipboard = Clipboard("before")
        let copied = try await clipboard.copy().run(wait: wait, interval: interval) {}
        #expect(copied == nil)
        #expect(clipboard.text == "before")
    }

    @Test func aKeyThatFailsOrACallerThatLeavesPutsTheOldTextBack() async throws {
        let failing = Clipboard("before")
        await #expect(throws: DeviceError.operationFailed("no key")) {
            _ = try await failing.copy().run(wait: wait, interval: interval) { throw DeviceError.operationFailed("no key") }
        }
        #expect(failing.text == "before")

        let left = Clipboard("before")
        let task = Task {
            try await left.copy().run(wait: .seconds(30), interval: interval) {}
        }
        while left.writes.isEmpty { try await Task.sleep(for: interval) }
        task.cancel()
        await #expect(throws: CancellationError.self) { _ = try await task.value }
        #expect(left.text == "before")
    }

    @Test func aClipboardTheMacMaySeeIsNeverWritten() async throws {
        let clipboard = Clipboard("before")
        let same = try await clipboard.copy(mayEmpty: false).run(wait: wait, interval: interval) {
            clipboard.deviceCopies("before")
        }
        #expect(same == nil)
        let other = try await clipboard.copy(mayEmpty: false).run(wait: wait, interval: interval) {
            clipboard.deviceCopies("after")
        }
        #expect(other == "after")
        #expect(clipboard.writes.isEmpty)
    }

    @Test func aCutOfTheSameTextIsSeenAndNothingIsPutBackAfterOne() async throws {
        let same = Clipboard("same")
        let cut = try await same.copy(putsBack: false).run(wait: wait, interval: interval) { same.deviceCopies("same") }
        #expect(cut == "same")

        // What the guest holds may be more than it hands over: writing would replace it.
        let unseen = Clipboard("before")
        let nothing = try await unseen.copy(putsBack: false).run(wait: wait, interval: interval) {}
        #expect(nothing == nil)
        #expect(unseen.writes == [""])

        // A key that never ran cut nothing.
        let failing = Clipboard("before")
        await #expect(throws: DeviceError.operationFailed("no key")) {
            _ = try await failing.copy(putsBack: false).run(wait: wait, interval: interval) {
                throw DeviceError.operationFailed("no key")
            }
        }
        #expect(failing.text == "before")
    }

    @Test func textTooLongToGiveBackIsNotTakenAway() async throws {
        let long = String(repeating: "a", count: EmulatorController.clipboardLimit + 1)
        let clipboard = Clipboard(long)
        let copied = try await clipboard.copy().run(wait: wait, interval: interval) {}
        #expect(copied == nil)
        #expect(clipboard.writes.isEmpty)
    }

    @Test func moreThanTheGuestTakesIsRefused() throws {
        try EmulatorController.checkClipboard(String(repeating: "a", count: EmulatorController.clipboardLimit))
        #expect(throws: DeviceError.operationFailed("An emulator takes 32 KiB of UTF-8 text on its clipboard at most.")) {
            try EmulatorController.checkClipboard(String(repeating: "é", count: EmulatorController.clipboardLimit / 2 + 1))
        }
    }

    @Test func longTextIsPastedInPiecesThatKeepItsCharactersWhole() {
        let text = String(repeating: "đường 👨‍👩‍👧 ", count: 5_000)
        let pieces = EmulatorController.clipboardPieces(text)
        #expect(pieces.count > 1)
        #expect(pieces.joined() == text)
        #expect(pieces.allSatisfy { $0.utf8.count <= EmulatorController.clipboardLimit })
        #expect(pieces.map(\.count).reduce(0, +) == text.count)
        #expect(EmulatorController.clipboardPieces("") == [])
    }
}

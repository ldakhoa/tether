import Foundation
import Testing
import TetherCore

@testable import TetherAndroid

struct AndroidClipboardTests {
    @Test func readsTheTextOfAClipDataMessage() {
        let message = EmulatorController.clipboardRequest("Xin chào 👋")
        #expect(EmulatorController.clipboardText(message) == "Xin chào 👋")
        #expect(EmulatorController.clipboardText(Data()).isEmpty)
    }

    @Test func theSameTextCopiedAgainCounts() async throws {
        let events = EmulatorClipboardEvents()
        events.received("same")
        let copied = try await ClipboardCopy.run(
            read: { try await events.latest() }, press: { events.received("same") }, interval: .milliseconds(5))
        #expect(copied == "same")
    }

    @Test func whatTheClipboardAlreadyHeldIsNotReturned() async throws {
        let events = EmulatorClipboardEvents()
        events.received("before")
        let copied = try await ClipboardCopy.run(
            read: { try await events.latest() }, press: {}, wait: .milliseconds(30), interval: .milliseconds(5))
        #expect(copied == nil)
    }

    @Test func aStreamThatEndsOrSaysNothingIsAFailure() async throws {
        let silent = EmulatorClipboardEvents()
        await #expect(throws: DeviceError.operationFailed("The emulator did not report its clipboard.")) {
            _ = try await silent.latest(wait: .milliseconds(30))
        }
        let ended = EmulatorClipboardEvents()
        ended.received("before")
        ended.ended(nil)
        await #expect(throws: DeviceError.operationFailed("The emulator stopped reporting its clipboard.")) {
            _ = try await ended.latest()
        }
    }
}

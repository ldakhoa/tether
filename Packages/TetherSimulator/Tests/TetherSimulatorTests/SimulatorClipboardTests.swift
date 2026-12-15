import Foundation
import Synchronization
import Testing
import TetherCore

@testable import TetherSimulator

/// Reading, copying and the rule for writing a simulator's pasteboard, on fakes: nothing here
/// runs a pasteboard command.
struct SimulatorClipboardTests {
    /// A pasteboard behind `devicectl` and behind `simctl`, which may fail or be empty.
    private final class Fake: Sendable {
        struct State {
            var text = ""
            var calls: [String] = []
            var devicectlFails = false
        }
        let state: Mutex<State>

        init(_ text: String, devicectlFails: Bool = false) {
            state = Mutex(State(text: text, devicectlFails: devicectlFails))
        }

        var pasteboard: SimulatorPasteboard {
            SimulatorPasteboard(udid: "test-device") { arguments, input in
                self.state.withLock { state in
                    state.calls.append(arguments[3])
                    if arguments[3] == "copy" { state.text = String(decoding: input ?? Data(), as: UTF8.self) }
                    let failed = state.devicectlFails && arguments[3] == "paste"
                    return ProcessOutput(
                        status: failed ? 1 : 0, standardOutputData: failed ? Data() : Data(state.text.utf8),
                        standardError: failed ? "No text." : "")
                }
            } otherRead: {
                self.state.withLock { state in
                    state.calls.append("pbpaste")
                    return ProcessOutput(status: 0, standardOutputData: Data(state.text.utf8), standardError: "")
                }
            }
        }

        var calls: [String] { state.withLock { $0.calls } }
        func put(_ text: String) { state.withLock { $0.text = text } }
    }

    @Test func readingWritesNothing() async throws {
        let fake = Fake("Xin chào 👋")
        #expect(try await fake.pasteboard.read() == "Xin chào 👋")
        #expect(fake.calls == ["paste"])
    }

    @Test func readsAnotherWayWhenDevicectlCannot() async throws {
        let fake = Fake("", devicectlFails: true)
        #expect(try await fake.pasteboard.read().isEmpty)
        #expect(fake.calls == ["paste", "pbpaste"])
    }

    @Test(arguments: [(false, HIDKey(0x06)), (true, HIDKey(0x1B))])
    func pressesCopyOrCutAndReturnsWhatItPutThere(cut: Bool, key: HIDKey) async throws {
        let fake = Fake("before")
        let copied = try await fake.pasteboard.copy(cut: cut, interval: .milliseconds(5)) { stroke in
            #expect(stroke == Keystroke(key: key, modifiers: .command))
            fake.put("after")
        }
        #expect(copied == "after")
        #expect(!fake.calls.contains("copy"))
    }

    @Test func returnsNothingWhenNothingNewWasCopied() async throws {
        let fake = Fake("from the Mac")
        let copied = try await fake.pasteboard.copy(
            cut: false, wait: .milliseconds(30), interval: .milliseconds(5)) { _ in }
        #expect(copied == nil)
    }

    /// Both reads of one copy go the same way, so a reader that fails on an empty pasteboard
    /// cannot make what was there look new.
    @Test func comparesWithTheReaderThatReadTheValueBefore() async throws {
        let fake = Fake("", devicectlFails: true)
        let copied = try await fake.pasteboard.copy(cut: false, interval: .milliseconds(5)) { _ in fake.put("new") }
        #expect(copied == "new")
        #expect(fake.calls.filter { $0 == "paste" }.count == 1)
    }

    @Test func emptiesThePasteboardWithoutReadingItBack() async throws {
        let fake = Fake("old")
        try await fake.pasteboard.paste("", insert: false) { _ in }
        #expect(fake.calls == ["copy"])
        #expect(fake.state.withLock { $0.text }.isEmpty)
    }

    @Test func syncsUnlessThePreferenceSaysNot() {
        #expect(SimulatorPasteboardSync.isOn(preference: nil))
        #expect(SimulatorPasteboardSync.isOn(preference: kCFBooleanTrue))
        #expect(SimulatorPasteboardSync.isOn(preference: 1 as CFNumber))
        #expect(!SimulatorPasteboardSync.isOn(preference: kCFBooleanFalse))
        #expect(!SimulatorPasteboardSync.isOn(preference: 0 as CFNumber))
        for value in ["NO", "False", "0"] {
            #expect(!SimulatorPasteboardSync.isOn(preference: value as CFString))
        }
    }

    @Test(arguments: ["", " ", "unknown", "disabled?", "0yes", "NOPE", "false true", "1", "YES"])
    func ambiguousPreferenceCannotAuthorizeWorkerClipboardAccess(_ value: String) {
        let syncs = SimulatorPasteboardSync.isOn(preference: value as CFString)
        #expect(syncs)
        let access = SimulatorClipboardAccess(platform: .iOS) { syncs }
        #expect(access.writeRefusal != nil)
        #expect(access.typingRefusal(of: "é") != nil)
    }

    @Test func writesOnlyWhileTheMacIsNotSyncing() {
        let synced = SimulatorClipboardAccess(platform: .iOS) { true }
        #expect(synced.unavailable == nil)
        #expect(synced.writeRefusal == "Simulator is syncing its pasteboard with this Mac's clipboard, so Tether "
            + "does not write it. Turn off Edit ▸ Automatically Sync Pasteboard in Simulator, or run "
            + "`defaults write com.apple.iphonesimulator PasteboardAutomaticSync -bool false` on the Mac.")
        #expect(synced.typingRefusal(of: "cafe é") == "Cannot type \"é\": the US keyboard layout has no key for it, "
            + "and Tether pastes only while Simulator is not syncing its pasteboard with this Mac's clipboard. "
            + "Turn off Edit ▸ Automatically Sync Pasteboard in Simulator, or run "
            + "`defaults write com.apple.iphonesimulator PasteboardAutomaticSync -bool false` on the Mac.")

        let apart = SimulatorClipboardAccess(platform: .iPadOS) { false }
        #expect(apart.writeRefusal == nil)
        #expect(apart.typingRefusal(of: "é") == nil)
    }

    @Test(arguments: [(DevicePlatform.watchOS, "watchOS"), (.visionOS, "visionOS")])
    func watchAndVisionSimulatorsHaveNoClipboard(platform: DevicePlatform, name: String) {
        let access = SimulatorClipboardAccess(platform: platform) { false }
        #expect(access.unavailable == "Tether cannot reach the clipboard of a \(name) simulator.")
        #expect(access.writeRefusal == access.unavailable)
        #expect(access.typingRefusal(of: "é") == "Cannot type \"é\": the US keyboard layout has no key for it, "
            + "and Tether cannot paste it on this simulator.")
    }
}

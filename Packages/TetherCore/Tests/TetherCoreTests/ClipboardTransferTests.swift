import Foundation
import Testing
import TetherCore
import TetherCoreTesting

/// Send Clipboard and Get Clipboard against a fake device and a clipboard held in memory, so
/// nothing reaches the Mac's clipboard.
@MainActor
struct ClipboardTransferTests {
    private let session = FakeSession(device: FakeBackend.sampleDevices()[0])

    @Test func sendPutsTheMacTextOnTheDeviceWithoutPasting() async throws {
        let clipboard = MemoryClipboard(text: "Xin chào 👋\nline two")
        #expect(try await ClipboardTransfer.send(from: clipboard, to: session) == .sent)
        #expect(try await session.pasteboardText() == "Xin chào 👋\nline two")
        #expect(session.events == [.pasteboard("Xin chào 👋\nline two", inserted: false)])
    }

    @Test func anEmptyMacClipboardSendsNothing() async throws {
        session.setPasteboard("kept")
        for clipboard in [MemoryClipboard(), MemoryClipboard(text: "")] {
            #expect(try await ClipboardTransfer.send(from: clipboard, to: session) == .nothingToSend)
        }
        #expect(try await session.pasteboardText() == "kept")
        #expect(session.events.isEmpty)
    }

    @Test func getPutsTheDeviceTextOnTheMacClipboard() async throws {
        session.setPasteboard("日本語")
        let clipboard = MemoryClipboard(text: "before")
        #expect(try await ClipboardTransfer.receive(from: session, into: clipboard) == .received)
        #expect(clipboard.text == "日本語")
    }

    @Test func anEmptyDevicePasteboardLeavesTheMacClipboardAlone() async throws {
        let clipboard = MemoryClipboard(text: "before")
        #expect(try await ClipboardTransfer.receive(from: session, into: clipboard) == .nothingToReceive)
        #expect(clipboard.text == "before")
    }

    @Test func aDeviceWithoutAPasteboardSaysSo() async {
        let clipboard = MemoryClipboard(text: "before")
        let session = NoPasteboardSession()
        await #expect(throws: DeviceError.unsupported("pasting text")) {
            try await ClipboardTransfer.send(from: clipboard, to: session)
        }
        await #expect(throws: DeviceError.unsupported("reading the pasteboard")) {
            try await ClipboardTransfer.receive(from: session, into: clipboard)
        }
        #expect(clipboard.text == "before")
    }
}

/// A device that has neither a pasteboard nor anything else beyond the defaults.
private final class NoPasteboardSession: DeviceSession {
    let device = FakeBackend.sampleDevices()[0]
    let capabilities: DeviceCapabilities = []
}

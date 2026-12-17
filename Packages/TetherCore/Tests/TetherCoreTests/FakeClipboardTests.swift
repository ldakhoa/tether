import Testing

import TetherCore
import TetherCoreTesting

struct FakeClipboardTests {
    @Test func theDemoDeviceHasItsOwnMadeUpClipboard() async throws {
        let session = FakeSession(device: FakeBackend.sampleDevices()[0])
        #expect(session.clipboardUnavailable == nil)
        #expect(try await session.clipboardText().isEmpty)
        #expect(try await session.copySelection(cut: false) == FakeSession.selectedText)
        #expect(try await session.clipboardText() == FakeSession.selectedText)
        try await session.setClipboardText("Xin chào")
        #expect(try await session.clipboardText() == "Xin chào")
    }
}

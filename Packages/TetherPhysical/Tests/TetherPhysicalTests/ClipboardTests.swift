import Testing

@testable import TetherPhysical

struct ClipboardTests {
    @MainActor @Test func aRealDeviceSaysWhyItHasNoClipboard() {
        #expect(PhysicalDeviceSession.clipboardReason.contains("real iPhone or iPad"))
        #expect(PhysicalDeviceSession.clipboardReason.contains("Pasting still types the text."))
    }
}

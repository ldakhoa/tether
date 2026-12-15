import Testing
import TetherCore
@testable import TetherSimulator

struct DirectTypingTests {
    @Test func onlyExplicitUserApps() throws {
        #expect(DirectTyping(nil) == nil)
        #expect(DirectTyping("  ") == nil)
        let policy = try #require(DirectTyping("dev.one, dev.two , dev.one, *, com.apple.Preferences, dev.*, ,"))
        #expect(policy.bundles == ["dev.one", "dev.two"])
        #expect(policy.allows(AppInfo(bundleID: "dev.one", name: "One", isSystemApp: false)))
        #expect(!policy.allows(AppInfo(bundleID: "dev.one", name: "One", isSystemApp: true)))
        #expect(!policy.allows(AppInfo(bundleID: "dev.other", name: "One", isSystemApp: false)))
        #expect(DirectTyping("*")?.bundles.isEmpty == true)
    }

    @Test func distinguishesRejectionFromUnconfirmedDelivery() throws {
        try DirectTyping.confirm(.changed)
        try DirectTyping.confirm(.identical)
        #expect(throws: DeviceError.operationFailed(PasteField.typingWarning)) { try DirectTyping.confirm(.refused) }
        #expect(throws: DeviceError.operationFailed(PasteField.typingWarning)) { try DirectTyping.confirm(.unchanged) }
        #expect(throws: DeviceError.operationFailed("Direct typing was not confirmed. Check the field before trying again.")) {
            try DirectTyping.confirm(.unknown)
        }
        #expect(throws: DeviceError.self) { try DirectTyping.confirm(.unavailable) }
        #expect(throws: DeviceError.self) { try DirectTyping.confirm(.unsupported) }
    }
}

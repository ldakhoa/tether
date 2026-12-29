import Testing
import TetherCore
@testable import TetherSimulator

struct DirectTypingTests {
    @Test func webTypingNeedsItsOwnExplicitBundleAndLeavesKeyboardCommandsAlone() throws {
        let native = try #require(DirectTyping("dev.native"))
        #expect(native.webBundles.isEmpty)
        #expect(!native.checksKeyboardText("hello"))
        let policy = try #require(DirectTyping("dev.native", webApps: " dev.web,dev.web,com.apple.Safari,* "))
        #expect(policy.bundles == ["dev.native", "dev.web"])
        #expect(policy.webBundles == ["dev.web"])
        #expect(!policy.allows(AppInfo(bundleID: "dev.web", name: "System", isSystemApp: true)))
        #expect(DirectTyping(nil, webApps: "dev.web")?.bundles == ["dev.web"])
        #expect(DirectTyping(nil, webApps: "  ") == nil)
        #expect(policy.checksKeyboardText("hello"))
        #expect(policy.checksKeyboardText("42"))
        for text in ["", "a", "back\t", "ok\n", "\r", "\u{7f}", "東京"] {
            #expect(!policy.checksKeyboardText(text))
        }
    }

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

    @Test func distinguishesAnUnreachableHelperFromAnUnfocusedField() {
        let warning = "If you used clear with auto or fill, the field may already be empty."
        #expect(throws: DeviceError.operationFailed("Direct typing is unavailable in the simulator sandbox. Use keys for US keyboard input. \(warning)")) {
            try DirectTyping.confirm(.helperUnavailable, sandboxed: true)
        }
        #expect(throws: DeviceError.operationFailed("Tether could not connect to the app's typing helper. Launch the app through Tether. \(warning)")) {
            try DirectTyping.confirm(.helperUnavailable)
        }
        #expect(throws: DeviceError.operationFailed("Launch the app through Tether and focus an editable field for direct typing.")) {
            try DirectTyping.confirm(.unavailable, sandboxed: true)
        }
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

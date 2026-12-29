import Testing
import TetherCore
@testable import TetherSimulator

struct AutomaticReplacementTests {
    private let refusal = DeviceError.operationFailed("The simulator sandbox blocks automatic typing for this text. The field was not cleared. Use keys for US keyboard input.")
    private let focus = DeviceError.operationFailed("Focus a field in an app enabled for direct typing on this Mac.")
    private let clipboard = SimulatorClipboardAccess(platform: .iOS) {
        Issue.record("A direct typing policy must not fall back to the pasteboard.")
        return false
    }

    @Test func pasteChecksSyncOnlyForTextTheKeyboardCannotProduce() async throws {
        for sandboxed in [false, true] {
            let synced = SimulatorClipboardAccess(platform: .iOS) { true }
            let reason = try #require(synced.typingRefusal(of: "Café"))
            await #expect(throws: DeviceError.operationFailed(reason)) {
                try await DirectTyping.checkReplacement("Café", policy: nil, sandboxed: sandboxed, clipboard: synced) { nil }
            }
            let separate = SimulatorClipboardAccess(platform: .iPadOS) { false }
            try await DirectTyping.checkReplacement("Café", policy: nil, sandboxed: sandboxed, clipboard: separate) { nil }
            try await DirectTyping.checkReplacement("OK", policy: nil, sandboxed: sandboxed, clipboard: synced) { nil }
        }
    }

    @Test func aDirectPolicyRejectsUnlistedAndMissingAppsBeforeClearing() async throws {
        let policy = try #require(DirectTyping("dev.native", webApps: "dev.web"))
        for app: AppInfo? in [
            AppInfo(bundleID: "dev.other", name: "Other", processID: 2),
            AppInfo(bundleID: "dev.native", name: "System", isSystemApp: true, processID: 3),
            AppInfo(bundleID: "dev.native", name: "No process"), nil,
        ] {
            await #expect(throws: focus) {
                try await DirectTyping.checkReplacement("đổi", policy: policy, sandboxed: false, clipboard: clipboard) { app }
            }
        }
        let native = AppInfo(bundleID: "dev.native", name: "Native", processID: 1)
        let web = AppInfo(bundleID: "dev.web", name: "Web", processID: 2)
        try await DirectTyping.checkReplacement("đổi", policy: policy, sandboxed: false, clipboard: clipboard) { native }
        try await DirectTyping.checkReplacement("abcd", policy: policy, sandboxed: false, clipboard: clipboard) { web }
    }

    @Test func aSandboxCannotUseDirectTypingForNonKeyboardText() async throws {
        let policy = try #require(DirectTyping("dev.native"))
        for text in ["đổi", "東京", "🔬"] {
            await #expect(throws: refusal) {
                try await DirectTyping.checkReplacement(text, policy: policy, sandboxed: true, clipboard: clipboard) {
                    Issue.record("A foreground app cannot make these characters typeable.")
                    return nil
                }
            }
        }
        for text in ["", "a", "1234", "OK\n"] {
            try await DirectTyping.checkReplacement(text, policy: policy, sandboxed: true, clipboard: clipboard) {
                Issue.record("Native keyboard text needs no app lookup.")
                return nil
            }
        }
    }

    @Test func webOptInChecksTheFrontAppOnlyForTextItWouldSendDirectly() async throws {
        let policy = try #require(DirectTyping("dev.native", webApps: "dev.web"))
        let web = AppInfo(bundleID: "dev.web", name: "Web", processID: 1)
        let native = AppInfo(bundleID: "dev.native", name: "Native", processID: 2)
        await #expect(throws: refusal) {
            try await DirectTyping.checkReplacement("1234", policy: policy, sandboxed: true, clipboard: clipboard) { web }
        }
        await #expect(throws: focus) {
            try await DirectTyping.checkReplacement("1234", policy: policy, sandboxed: true, clipboard: clipboard) { nil }
        }
        try await DirectTyping.checkReplacement("1234", policy: policy, sandboxed: true, clipboard: clipboard) { native }
        try await DirectTyping.checkReplacement("1", policy: policy, sandboxed: true, clipboard: clipboard) { web }
        try await DirectTyping.checkReplacement("OK\n", policy: policy, sandboxed: true, clipboard: clipboard) { web }
    }

    @Test func aPreviousCheckDoesNotAuthorizeTheNextApp() async throws {
        let policy = try #require(DirectTyping("dev.native"))
        let app = AppInfo(bundleID: "dev.native", name: "Native", processID: 1)
        try await DirectTyping.checkReplacement("東京", policy: policy, sandboxed: false, clipboard: clipboard) { app }
        await #expect(throws: focus) {
            try await policy.automaticTarget(for: "東京", keyboard: false) {
                AppInfo(bundleID: "dev.other", name: "Other", processID: 2)
            }
        }
    }
}

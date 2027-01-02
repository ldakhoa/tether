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
            let paste = try await DirectTyping.checkReplacement("Café", policy: nil, sandboxed: sandboxed, clipboard: separate) { nil }
            let keys = try await DirectTyping.checkReplacement("OK", policy: nil, sandboxed: sandboxed, clipboard: synced) { nil }
            #expect(paste == nil && keys == nil)
        }
    }

    @Test func aDirectPolicyRejectsUnlistedAndMissingAppsBeforeClearing() async throws {
        let policy = try #require(DirectTyping("dev.native", webApps: "dev.web"))
        for app: AppInfo? in [
            AppInfo(bundleID: "dev.other", name: "Other", processID: 2),
            AppInfo(bundleID: "dev.native", name: "System", isSystemApp: true, processID: 3),
            AppInfo(bundleID: "dev.native", name: "Invalid process", processID: 0),
            AppInfo(bundleID: "dev.native", name: "No process"), nil,
        ] {
            await #expect(throws: focus) {
                try await DirectTyping.checkReplacement("đổi", policy: policy, sandboxed: false, clipboard: clipboard) { app }
            }
        }
    }

    @Test func onlyApprovedInAppEditsReturnAProcessAndReplaceOnce() async throws {
        let policy = try #require(DirectTyping("dev.native", webApps: "dev.web"))
        let native = AppInfo(bundleID: "dev.native", name: "Native", processID: 1)
        let web = AppInfo(bundleID: "dev.web", name: "Web", processID: 2)
        for (text, app, isWeb) in [("đổi", native, false), ("東京🙂", web, true), ("abcd", web, true)] {
            let target = try await DirectTyping.checkReplacement(text, policy: policy, sandboxed: false, clipboard: clipboard) { app }
            let pid = try #require(target?.pid)
            #expect(pid == app.processID)
            var calls = 0
            try await DirectTyping.replaceInApp(text, processID: pid, policy: policy, sandboxed: false) {
                app
            } replace: { bundle, useWeb in
                calls += 1
                #expect(bundle == app.bundleID)
                #expect(useWeb == isWeb)
                return .changed
            }
            #expect(calls == 1)
        }
        let keys = try await DirectTyping.checkReplacement("abcd", policy: policy, sandboxed: false, clipboard: clipboard) { native }
        #expect(keys == nil)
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
        let policy = try #require(DirectTyping("dev.native", webApps: "dev.web"))
        let original = AppInfo(bundleID: "dev.native", name: "Native", processID: 1)
        let target = try await DirectTyping.checkReplacement("東京", policy: policy, sandboxed: false, clipboard: clipboard) { original }
        let pid = try #require(target?.pid)
        for app: AppInfo? in [
            AppInfo(bundleID: "dev.native", name: "Relaunched", processID: 2),
            AppInfo(bundleID: "dev.web", name: "Also allowed", processID: 3),
            AppInfo(bundleID: "dev.other", name: "Other", processID: 4), nil,
        ] {
            await #expect(throws: focus) {
                try await DirectTyping.replaceInApp("東京", processID: pid, policy: policy, sandboxed: false) {
                    app
                } replace: { _, _ in
                    Issue.record("The foreground process changed.")
                    return .changed
                }
            }
        }
        let routes: [(String, DirectTyping?)] = [("東京", nil), ("東京", DirectTyping("dev.other")), ("1234", policy)]
        for (text, current) in routes {
            await #expect(throws: focus) {
                try await DirectTyping.replaceInApp(text, processID: pid, policy: current, sandboxed: false) {
                    original
                } replace: { _, _ in
                    Issue.record("The app no longer qualifies for this route.")
                    return .changed
                }
            }
        }
        await #expect(throws: refusal) {
            try await DirectTyping.replaceInApp("東京", processID: pid, policy: policy, sandboxed: true) {
                Issue.record("Sandboxed input must stop before a foreground lookup.")
                return original
            } replace: { _, _ in
                Issue.record("Sandboxed input reached the helper.")
                return .changed
            }
        }
    }

    @Test func anUnconfirmedReplacementIsNeverRetried() async throws {
        let app = AppInfo(bundleID: "dev.native", name: "Native", processID: 1)
        var calls = 0
        await #expect(throws: DeviceError.operationFailed("Direct typing was not confirmed. Check the field before trying again.")) {
            try await DirectTyping.replaceInApp("東京", processID: 1, policy: DirectTyping("dev.native"), sandboxed: false) {
                app
            } replace: { _, _ in
                calls += 1
                return .unknown
            }
        }
        #expect(calls == 1)
    }
}

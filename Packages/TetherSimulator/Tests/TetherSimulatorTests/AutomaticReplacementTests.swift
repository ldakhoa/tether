import Testing
import TetherCore
@testable import TetherSimulator

struct AutomaticReplacementTests {
    private let refusal = DeviceError.operationFailed("The simulator sandbox blocks automatic typing for this text. The field was not cleared. Use keys for US keyboard input.")

    @Test func aSandboxCannotUseDirectTypingForNonKeyboardText() async throws {
        let policy = try #require(DirectTyping("dev.native"))
        for text in ["đổi", "東京", "🔬"] {
            await #expect(throws: refusal) {
                try await policy.checkSandboxReplacement(text) {
                    Issue.record("A foreground app cannot make these characters typeable.")
                    return nil
                }
            }
        }
        for text in ["", "a", "1234", "OK\n"] {
            try await policy.checkSandboxReplacement(text) {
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
            try await policy.checkSandboxReplacement("1234") { web }
        }
        await #expect(throws: refusal) {
            try await policy.checkSandboxReplacement("1234") { nil }
        }
        try await policy.checkSandboxReplacement("1234") { native }
        try await policy.checkSandboxReplacement("1") { web }
        try await policy.checkSandboxReplacement("OK\n") { web }
    }
}

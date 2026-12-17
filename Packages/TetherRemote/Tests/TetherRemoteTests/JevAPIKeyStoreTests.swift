#if os(macOS)
import Foundation
import Testing
import TetherRemoteHost
import TetherRemoteKit

private actor ProtectedRunner: RemoteAppLogRunner, RemoteFlowRunner, RemoteAppInstaller {
    private(set) var installed: [String] = []
    func tools() async -> [RemoteTool] { [RemoteTool(name: "read_logs", title: "Logs")] }
    func askingTools() async -> Set<String> { ["uninstall_app"] }
    func hostTools() async -> Set<String> { ["create_device"] }
    func call(_ call: RemoteToolCall) async throws -> RemoteToolOutput {
        RemoteToolOutput(text: call.clientID)
    }
    func validateLogDevice(_ deviceID: String) async throws {
        guard deviceID == "mine" else { throw RemoteToolRefusal("Another device") }
    }
    func replay(_ call: RemoteToolCall, permitted: @escaping @Sendable () -> Bool) async throws -> String {
        guard permitted() else { throw RemoteToolRefusal("Released") }
        return call.deviceID
    }
    func installUploadedApp(clientID: String, clientName: String, deviceID: String, file: URL) async throws {
        installed.append(contentsOf: [clientID, clientName, deviceID, file.lastPathComponent])
        throw RemoteToolRefusal("Not approved")
    }
}

struct JevAPIKeyStoreTests {
    @Test func settingsKeepTheOriginalApprovalAndDeviceChecks() async throws {
        let base = ProtectedRunner()
        let runner = BrowserJevSettings(
            base, keys: JevAPIKeyStore(temporary: MemorySecureStore()), read: { .off }, write: { _ in }
        )
        #expect(await runner.askingTools() == ["uninstall_app"])
        #expect(await runner.hostTools().contains("create_device"))
        #expect(await runner.tools().contains { $0.name == "read_logs" })
        let call = RemoteToolCall(clientID: "a", clientName: "Tester", deviceID: "mine", tool: "read_logs", argumentsJSON: "{}")
        #expect(try await runner.call(call).text == "a")
        try await runner.validateLogDevice("mine")
        await #expect(throws: RemoteToolRefusal.self) { try await runner.validateLogDevice("other") }
        #expect(try await runner.replay(call, permitted: { true }) == "mine")
        await #expect(throws: RemoteToolRefusal.self) { try await runner.replay(call, permitted: { false }) }
        await #expect(throws: RemoteToolRefusal.self) {
            try await runner.installUploadedApp(
                clientID: "a", clientName: "Tester", deviceID: "mine", file: URL(filePath: "/tmp/example.apk")
            )
        }
        #expect(await base.installed == ["a", "Tester", "mine", "example.apk"])
    }

    @Test func replacingAndRemovingTheKeyTakesEffectForTheNextRead() async throws {
        let keys = JevAPIKeyStore(temporary: MemorySecureStore())
        #expect(!keys.persistent)
        #expect(try await !keys.hasKey())
        #expect(try await keys.apiKey() == nil)
        try await keys.save("  first-value\n")
        #expect(try await keys.hasKey())
        #expect(try await keys.apiKey() == "first-value")
        try await keys.save("second-value")
        for invalid in ["", " ", "bad key", "bad\r\nheader", String(repeating: "x", count: 4097)] {
            await #expect(throws: RemoteToolRefusal.self) { try await keys.save(invalid) }
        }
        #expect(try await keys.apiKey() == "second-value")
        try await keys.remove()
        #expect(try await !keys.hasKey())
        #expect(try await keys.apiKey() == nil)
    }
}
#endif

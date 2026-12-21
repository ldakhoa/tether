import Foundation
import Testing
import TetherAgent
import TetherCore
import TetherCoreTesting
import TetherHost
import TetherRecording

/// Supply the capabilities of the app without linking SwiftUI or launching a window.
private final class AppControls: AgentWindowControl, AgentAppControl, AgentBrowserControl, AgentDeviceHolds {
    // The app can join Fleet at runtime. Its device holds are present even before it joins.
    func agentCall(deviceID: String) async -> String? { nil }
    // This fixture never joins Fleet. Its local recordings end when the host stops.
    func claimWork(deviceID: String) async -> AgentWorkAdmission {
        .allowed(AgentWorkPermit(renew: { nil }) { { _ in true } })
    }
    func release(deviceID: String) async -> Bool { false }
    func perform(_ action: AgentWindowAction, on device: DeviceID) async throws -> String { action.rawValue }
    func settings() async throws -> [AgentSetting] { [] }
    func change(_ key: String, to value: String) async throws -> String { throw CancellationError() }
    func exportDiagnostics(into folder: URL) async throws -> AgentDiagnosticsExport { throw CancellationError() }
    func startBrowserPairing(_ request: AgentBrowserPairingRequest) async throws -> AgentBrowserPairing {
        throw CancellationError()
    }
}

private func listed(_ client: TestMCP) throws -> Set<String> {
    let result = try client.request("tools/list")
    return Set(try #require(result["tools"] as? [[String: Any]]).compactMap { $0["name"] as? String })
}

private func appHost(in directory: URL, headless: Bool) async throws -> TetherHost {
    let controls = AppControls()
    let registry = DeviceRegistry(backends: [FakeBackend(makeSession: {
        FakeSession(device: $0, pixelSize: CGSize(width: 320, height: 640), scale: 1)
    })])
    await registry.refresh()
    let host = TetherHost(
        registry: registry, approvals: FixedApprovalProvider(.deny), handoff: FixedHandoffProvider(.declined),
        recordingOptions: { RecordingOptions(directory: directory, writeIndex: IndexedRecordingService.writesIndex) },
        networkDirectory: directory.appending(path: "Network"),
        socketURL: directory.appending(path: "mcp.sock"), serverVersion: "test",
        helper: directory.appending(path: "tether-mcp")
    ) { options in
        options.app = controls
        options.window = controls
        options.browser = controls
        options.deviceHolds = controls
        options.headless = headless
        options.buildHistoryStore = directory.appending(path: "Builds.json")
        options.reviewsFolder = directory.appending(path: "Reviews")
        options.runGoalConfig = directory.appending(path: "run-goal.json")
    }
    #expect(host.agentServer.status == .stopped)
    #expect(!FileManager.default.fileExists(atPath: host.agentServer.socketURL.path))
    try await host.agentServer.start()
    return host
}

@Test func windowAndHeadlessHostsDifferFromServeOnlyByDeclaredCapabilities() async throws {
    let daemon = try TestDaemon(arguments: ["--device-sessions"])
    _ = try await daemon.event("started")
    let client = try TestMCP(socket: daemon.socket)
    _ = try client.initialize()
    let standalone = try listed(client)
    #expect(standalone.contains("release_device"))
    try await daemon.stop()

    for headless in [false, true] {
        let directory = URL(filePath: "/tmp/host-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: directory) }
        let host = try await appHost(in: directory, headless: headless)
        let client = try TestMCP(socket: host.agentServer.socketURL)
        let info = try client.initialize()
        #expect((info["instructions"] as? String)?.contains("Tether is running headless") == headless)
        let appOnly = TetherAgentServer.toolsNeedingApp.filter { !$0.isListed }.map(\.name)
        let expected = standalone.union(headless ? ["export_diagnostics"] : appOnly)
        #expect(try listed(client) == expected)
        await host.agentServer.stop()
        await host.stopCaptures()
    }
}

@Test func aTapThroughMCPLandsInBothTheWindowRecordingAndTheRollingBuffer() async throws {
    let directory = URL(filePath: "/tmp/host-\(UUID().uuidString)")
    defer { try? FileManager.default.removeItem(at: directory) }
    let host = try await appHost(in: directory, headless: false)
    let client = try TestMCP(socket: host.agentServer.socketURL)
    _ = try client.initialize()
    let session = try await host.registry.session(for: "FAKE-IPHONE")
    let recording = try await host.recording.startRecording(of: session, to: nil, writeIndex: true)
    #expect(await host.agentServer.runningRecording(on: "FAKE-IPHONE") == recording.url)
    let start = try client.call("buffer_start", arguments: ["device": "FAKE-IPHONE"])
    try #require(start["isError"] as? Bool != true, "\(start)")
    let tap = try client.call("tap", arguments: ["device": "FAKE-IPHONE", "x": 80, "y": 320])
    try #require(tap["isError"] as? Bool != true, "\(tap)")
    let result = try await host.recording.finishRecording(deviceID: "FAKE-IPHONE")
    let index = try RecordingIndexReader.read(from: #require(result.indexURL))
    #expect(index.events.map(\.kind) == [.tap])
    #expect(index.events.first?.x == 0.25)
    #expect(index.events.first?.y == 0.5)
    let timeline = try client.call("buffer_list", arguments: ["device": "FAKE-IPHONE"])
    let content = try #require(timeline["content"] as? [[String: Any]])
    let text = try #require(content.first?["text"] as? String)
    let buffer = try #require(JSONSerialization.jsonObject(with: Data(text.utf8)) as? [String: Any])
    let events = try #require(buffer["events"] as? [[String: Any]])
    let input = try #require(events.first?["input"] as? [String: Any])
    #expect(events.count == 1)
    #expect(input["kind"] as? String == "tap")
    #expect(input["x"] as? Double == 0.25)
    #expect(input["y"] as? Double == 0.5)
    await host.agentServer.stop()
    await host.stopCaptures()
}

@Test func openingAnotherHostKeepsTheDaemonAndItsActiveSessionIntact() async throws {
    let daemon = try TestDaemon()
    _ = try await daemon.event("started")
    let client = try TestMCP(socket: daemon.socket)
    _ = try client.initialize()
    let state = daemon.socket.appendingPathExtension("state")
    let owner = try Data(contentsOf: state)
    let second = TetherAgentServer(
        registry: DeviceRegistry(backends: []), approvals: FixedApprovalProvider(.deny),
        socketURL: daemon.socket, serverVersion: "test"
    )
    #expect(try Data(contentsOf: state) == owner)
    let error = await #expect(throws: TetherAgentServerError.self) { try await second.start() }
    #expect(error?.kind == .alreadyRunning)
    await second.stop()
    #expect(try Data(contentsOf: state) == owner)
    #expect(try client.call("list_devices")["isError"] as? Bool != true)
    try await daemon.stop()
    try await second.start()
    #expect(second.status == .running(clientCount: 0))
    await second.stop()
}

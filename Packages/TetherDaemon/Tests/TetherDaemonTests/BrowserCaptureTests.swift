import Foundation
import Network
import Testing
@testable import TetherRemoteClient

private let iPhone = "FAKE-IPHONE"

@Test func aPairedBrowserHasNoNetworkCaptureByDefault() async throws {
    let daemon = try TestDaemon(arguments: ["--web-api-only", "--web-port", "0", "--pair"])
    let browser = try await pairedBrowser(daemon)
    let tools = try await browser.tools().map(\.name)
    #expect(tools.contains("describe_ui"))
    #expect(!tools.contains { $0.hasPrefix("network_") })
    do {
        _ = try await browser.callTool("network_status", on: iPhone)
        Issue.record("A browser read the capture although it was not allowed.")
    } catch RemoteSessionError.failed(let error) {
        #expect(error.message.contains("tether serve --browser-network-capture"))
    }
    browser.close()
    try await daemon.stop()
}

@Test func theCaptureFlagGivesAPairedBrowserTheNetworkTools() async throws {
    let state = URL(filePath: "/tmp/td-state-\(UUID().uuidString)")
    defer { try? FileManager.default.removeItem(at: state) }
    let daemon = try TestDaemon(arguments: [
        "--web-api-only", "--web-port", "0", "--pair", "--browser-network-capture", "--state-dir", state.path,
    ])
    _ = try await daemon.event("browser_network_capture")
    let browser = try await pairedBrowser(daemon)
    let tools = try await browser.tools().map(\.name)
    // All but the one that writes a file on the host: the page builds its HAR itself.
    #expect(Set(tools.filter { $0.hasPrefix("network_") }) == networkTools.subtracting(["network_export_har"]))

    let started = try await browser.callTool("network_start", on: iPhone)
    #expect(!started.isError, "\(started.text)")
    let status = try await browser.callTool("network_status", on: iPhone, argumentsJSON: #"{"format":"json"}"#)
    let object = try #require(JSONSerialization.jsonObject(with: Data(status.text.utf8)) as? [String: Any])
    #expect(object["capturing"] as? Bool == true)
    // The certificate the proxy signs with is kept with the daemon's own state.
    let kept = try FileManager.default.contentsOfDirectory(atPath: state.appending(path: "Network").path)
    #expect(kept.contains { $0.hasSuffix(".pem") }, "\(kept)")
    let stopped = try await browser.callTool("network_stop", on: iPhone)
    #expect(!stopped.isError, "\(stopped.text)")
    browser.close()
    try await daemon.stop()
}

@Test func aBrowserGetsTheRecentOrderTheDaemonKeptFromEarlierRuns() async throws {
    let state = URL(filePath: "/tmp/td-state-\(UUID().uuidString)")
    defer { try? FileManager.default.removeItem(at: state) }
    try FileManager.default.createDirectory(at: state, withIntermediateDirectories: false)
    // What an earlier run left: the iPhone used later than anything this run does.
    let file = state.appending(path: "RecentDevices.json")
    try JSONEncoder().encode([iPhone: 9_000_000_000.0]).write(to: file)

    let daemon = try TestDaemon(arguments: [
        "--web-api-only", "--web-port", "0", "--pair", "--state-dir", state.path,
    ])
    _ = try await daemon.event("started")
    let client = try TestMCP(socket: daemon.socket)
    _ = try client.initialize()
    let boot = try client.call("boot_device", arguments: ["device": "FAKE-IPAD"])
    #expect(boot["isError"] as? Bool != true)

    let browser = try await pairedBrowser(daemon)
    var order: [String] = []
    for await devices in browser.deviceUpdates() {
        order = devices.map(\.id)
        if devices.contains(where: { $0.id == "FAKE-IPAD" && $0.state == .booted }) { break }
    }
    // Both are running, and by name the iPad would come first.
    #expect(order == [iPhone, "FAKE-IPAD", "FAKE-PHONE"])
    browser.close()
    try await daemon.stop()

    let used = try JSONDecoder().decode([String: Double].self, from: Data(contentsOf: file))
    #expect(used[iPhone] == 9_000_000_000.0)
    #expect(used["FAKE-IPAD"] != nil)
}

@Test func aPairedBrowserReadsAndChangesSettingsWithoutAnAnswerAndNeverAProtectedOne() async throws {
    let state = URL(filePath: "/tmp/td-state-\(UUID().uuidString)")
    defer { try? FileManager.default.removeItem(at: state) }
    // Detached and with no --allow: an agent's change would be refused with nobody to answer.
    let daemon = try TestDaemon(arguments: ["--web-api-only", "--web-port", "0", "--pair", "--state-dir", state.path])
    let browser = try await pairedBrowser(daemon)
    let tools = try await browser.tools().map(\.name)
    #expect(tools.contains("get_tether_settings"))
    #expect(tools.contains("set_tether_setting"))
    #expect(!tools.contains("export_diagnostics"))

    let read = try await browser.callTool("get_tether_settings", on: "")
    #expect(!read.isError, "\(read.text)")
    #expect(read.text.contains("\"pane\":\"Simulators\""), "\(read.text)")
    let changed = try await browser.callTool(
        "set_tether_setting", on: "", argumentsJSON: #"{"key":"slim_simulators","value":false}"#)
    #expect(!changed.isError, "\(changed.text)")

    for arguments in [
        #"{"key":"ask_before_risky_actions","value":false}"#, #"{"key":"remote_control","value":false}"#,
        #"{"key":"show_touches","value":false}"#, #"{"key":"volume","value":1}"#,
        #"{"key":"slim_simulators","value":true,"device":"FAKE-IPHONE"}"#,
    ] {
        let refused: Bool
        do {
            refused = try await browser.callTool("set_tether_setting", on: "", argumentsJSON: arguments).isError
        } catch {
            refused = true
        }
        #expect(refused, "\(arguments)")
    }
    browser.close()
    try await daemon.stop()

    let stored = try JSONSerialization.jsonObject(with: Data(contentsOf: state.appending(path: "Settings.json"))) as? [String: Any]
    #expect(stored?["slim_simulators"] as? Bool == false)
}

@Test func aPairedBrowserSeesWhatAgentsDoOnTheStandaloneHost() async throws {
    let state = URL(filePath: "/tmp/td-state-\(UUID().uuidString)")
    defer { try? FileManager.default.removeItem(at: state) }
    let daemon = try TestDaemon(arguments: ["--web-api-only", "--web-port", "0", "--pair", "--state-dir", state.path])
    _ = try await daemon.event("started")
    // An agent acts before any browser is paired.
    let agent = try TestMCP(socket: daemon.socket)
    _ = try agent.initialize()
    let boot = try agent.call("boot_device", arguments: ["device": "FAKE-IPAD"])
    #expect(boot["isError"] as? Bool != true)

    let browser = try await pairedBrowser(daemon)
    var updates = browser.agentUpdates().makeAsyncIterator()
    let first = try #require(await updates.next())
    #expect(first.replaces)
    guard case .running(let agents) = first.server.status else {
        Issue.record("the server is not running: \(first.server.status)")
        return
    }
    #expect(agents >= 1)
    let booted = try #require(first.activity.first { $0.tool == "boot_device" })
    #expect(booted.deviceId == "FAKE-IPAD")
    #expect(booted.outcome == .succeeded)
    #expect(!booted.byThisClient)
    // How to connect an agent to this host: its own helper, told this host's socket.
    let claude = try #require(first.setup.first { $0.client == "Claude Code" })
    #expect(claude.snippet.contains("--env \"TETHER_MCP_SOCKET=\(daemon.socket.path)\""), "\(claude.snippet)")
    #expect(claude.snippet.contains("/tether-mcp\""), "\(claude.snippet)")

    // The browser's own debugging tool call shows up as its own.
    _ = try await browser.callTool("get_tether_settings", on: "")
    var own: RemoteActivity?
    while own == nil, let update = await updates.next() {
        own = update.activity.first { $0.tool == "get_tether_settings" }
    }
    #expect(own?.byThisClient == true)
    browser.close()
    try await daemon.stop()
}

/// Pairs with the daemon over its WebSocket as the page does.
private func pairedBrowser(_ daemon: TestDaemon) async throws -> RemoteSession {
    let pairing = try await daemon.event("pairing")
    let port = try #require(pairing["port"].flatMap(UInt16.init))
    let code = try #require(pairing["code"])
    let credentials = try ClientCredentials(store: MemorySecureStore(), deviceName: "Test Browser")
    let options = NWProtocolWebSocket.Options(.version13)
    options.autoReplyPing = true
    options.setAdditionalHeaders([("Origin", "http://localhost:\(port)")])
    let parameters = NWParameters(tls: nil, tcp: NWProtocolTCP.Options())
    parameters.defaultProtocolStack.applicationProtocols.insert(options, at: 0)
    let url = try #require(URL(string: "ws://localhost:\(port)/ws"))
    return try await RemoteSession.open(
        endpoint: .hostPort(host: "127.0.0.1", port: try #require(NWEndpoint.Port(rawValue: port))),
        connection: try RemoteClientConnection.pair(config: credentials.config, code: code),
        credentials: credentials, timeout: .seconds(10),
        channel: RemoteChannel(connection: NWConnection(to: .url(url), using: parameters), framing: .webSocket)
    )
}

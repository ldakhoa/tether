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
    for name in ["get_device_control", "set_up_device_control", "remove_device_control"] {
        #expect(!tools.contains(name))
    }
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

@Test func aPairedBrowserManagesJevWithoutReadingBackTheKey() async throws {
    let state = URL(filePath: "/tmp/td-jev-\(UUID().uuidString)")
    defer { try? FileManager.default.removeItem(at: state) }
    let daemon = try TestDaemon(arguments: ["--web-api-only", "--web-port", "0", "--pair", "--state-dir", state.path])
    let browser = try await pairedBrowser(daemon)
    let tools = try await browser.tools().map(\.name)
    #expect(Set(["get_jev_settings", "set_jev_settings", "set_jev_api_key"]).isSubset(of: tools))
    let saved = try await browser.callTool(
        "set_jev_api_key", on: "", argumentsJSON: #"{"action":"save","apiKey":"test-value"}"#
    )
    #expect(!saved.isError && saved.text.contains(#""hasKey":true"#))
    #expect(!saved.text.contains("test-value"))
    let enabled = try await browser.callTool(
        "set_jev_settings", on: "", argumentsJSON: #"{"scope":"all","expected":"off"}"#
    )
    #expect(!enabled.isError && enabled.text.contains(#""scope":"all""#))
    for (tool, args) in [
        ("set_jev_settings", #"{"scope":"off","expected":"off"}"#),
        ("set_jev_settings", #"{"scope":"all"}"#),
        ("set_jev_settings", #"{"scope":"app:com.example.Other","expected":"all"}"#),
        ("set_jev_settings", #"{"bundleId":"com.example.Sample","expected":""}"#),
        ("set_tether_setting", #"{"key":"jev_enabled","value":"true"}"#),
        ("set_jev_api_key", #"{"action":"read"}"#),
        ("set_jev_api_key", #"{"action":"save","apiKey":"bad key"}"#),
        ("set_tether_setting", #"{"key":"jev_bundle_id","value":"com.example.Other"}"#),
    ] {
        do {
            let reply = try await browser.callTool(tool, on: "", argumentsJSON: args)
            #expect(reply.isError)
        } catch RemoteSessionError.failed { }
    }
    let read = try await browser.callTool("get_jev_settings", on: "")
    #expect(read.text.contains(#""scope":"all""#) && !read.text.contains("test-value"))
    let removed = try await browser.callTool("set_jev_api_key", on: "", argumentsJSON: #"{"action":"remove"}"#)
    #expect(removed.text.contains(#""hasKey":false"#))
    let off = try await browser.callTool(
        "set_jev_settings", on: "", argumentsJSON: #"{"scope":"off","expected":"all"}"#
    )
    #expect(!off.isError && off.text.contains(#""scope":"off""#))
    browser.close()
    try await daemon.stop()
    let file = try String(contentsOf: state.appending(path: "Settings.json"), encoding: .utf8)
    #expect(!file.contains("test-value"))
    let settings = try #require(JSONSerialization.jsonObject(with: Data(file.utf8)) as? [String: Any])
    #expect(settings["jev_enabled"] as? Bool == false)
    #expect(settings["jev_bundle_id"] == nil)
}

@Test func aJoinedMacExposesNoStandaloneJevSettingsEvenToAPairedBrowser() async throws {
    let state = URL(filePath: "/tmp/td-fleet-jev-\(UUID().uuidString)")
    defer { try? FileManager.default.removeItem(at: state) }
    let daemon = try TestDaemon(arguments: [
        "--web-api-only", "--web-port", "0", "--pair", "--state-dir", state.path,
        "--hub", "http://127.0.0.1:1", "--allow-display-sleep",
    ], environment: ["TETHER_HUB_TOKEN": "thub_host_test", "TETHER_JEV_BUNDLE_ID": "com.example.Sample"])
    let browser = try await pairedBrowser(daemon)
    let tools = try await browser.tools().map(\.name)
    #expect(tools.contains("describe_ui"))
    #expect(tools.contains("set_tether_setting"))
    #expect(!tools.contains(where: { $0.contains("jev") }))
    // Nor the run_goal switch: the hub's browser is not the person at this Mac.
    #expect(!tools.contains(where: { $0.contains("run_goal") }))
    for (tool, arguments) in [
        ("get_jev_settings", "{}"),
        ("set_jev_settings", #"{"scope":"all","expected":"off"}"#),
        ("set_jev_settings", #"{"scope":"off","expected":"all"}"#),
        ("set_jev_settings", #"{"bundleId":"","expected":"com.example.Sample"}"#),
        ("set_tether_setting", #"{"key":"jev_enabled","value":"true"}"#),
        ("set_jev_api_key", #"{"action":"save","apiKey":"test-value"}"#),
    ] {
        do {
            let reply = try await browser.callTool(tool, on: "", argumentsJSON: arguments)
            #expect(reply.isError)
        } catch RemoteSessionError.failed { }
    }
    browser.close()
    try await daemon.stop()
    #expect(!FileManager.default.fileExists(atPath: state.appending(path: "Settings.json").path))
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

@Test func restartingServeInvalidatesTheLinkAndBrowserIdentity() async throws {
    let state = URL(filePath: "/tmp/td-state-\(UUID().uuidString)")
    defer { try? FileManager.default.removeItem(at: state) }
    let arguments = ["--web-api-only", "--web-port", "0", "--session-pair", "--state-dir", state.path]
    let first = try TestDaemon(arguments: arguments)
    let link = try await first.event("pairing")
    let browser = try await pairedBrowser(first)
    let hostID = browser.mac.id
    browser.close()
    try await first.stop()

    let second = try TestDaemon(arguments: arguments)
    let next = try await second.event("pairing")
    #expect(link["code"] != next["code"])
    let fresh = try await pairedBrowser(second)
    #expect(fresh.mac.id != hostID)
    fresh.close()
    try await second.stop()
}

/// Pairs with the daemon over its WebSocket as the page does.
func pairedBrowser(
    _ daemon: TestDaemon, using identity: ClientCredentials? = nil, reconnect: PairedMac? = nil, token: String? = nil
) async throws -> RemoteSession {
    let pairing = try await daemon.event("pairing")
    let port = try #require(pairing["port"].flatMap(UInt16.init))
    let code = try #require(pairing["code"])
    let credentials = try identity ?? ClientCredentials(store: MemorySecureStore(), deviceName: "Test Browser")
    let connection = try reconnect.map {
        try RemoteClientConnection.connect(config: credentials.config, host: $0.pairedHost)
    } ?? RemoteClientConnection.pair(config: credentials.config, code: token ?? code)
    let options = NWProtocolWebSocket.Options(.version13)
    options.autoReplyPing = true
    options.setAdditionalHeaders([("Origin", "http://localhost:\(port)")])
    let parameters = NWParameters(tls: nil, tcp: NWProtocolTCP.Options())
    parameters.defaultProtocolStack.applicationProtocols.insert(options, at: 0)
    let url = try #require(URL(string: "ws://localhost:\(port)/ws"))
    return try await RemoteSession.open(
        endpoint: .hostPort(host: "127.0.0.1", port: try #require(NWEndpoint.Port(rawValue: port))),
        connection: connection,
        credentials: credentials, timeout: .seconds(10),
        channel: RemoteChannel(connection: NWConnection(to: .url(url), using: parameters), framing: .webSocket)
    )
}

@Test func managingBrowserSessionsKeepsTheDaemonAndOtherClientsRunning() async throws {
    let daemon = try TestDaemon(arguments: [
        "--web-api-only", "--web-port", "0", "--session-pair", "--allow", "manage_browser_clients",
    ])
    let pairing = try await daemon.event("pairing")
    let client = try TestMCP(socket: daemon.socket)
    _ = try client.initialize()
    func manage(_ action: String, id: String? = nil) throws -> [String: Any] {
        var arguments = ["action": action]
        arguments["id"] = id
        let response = try client.call("manage_browser_clients", arguments: arguments)
        try #require(response["isError"] as? Bool != true)
        let content = try #require(response["content"] as? [[String: Any]])
        let text = try #require(content.first?["text"] as? String)
        return try #require(JSONSerialization.jsonObject(with: Data(text.utf8)) as? [String: Any])
    }
    func connected() throws -> Set<String> {
        let list = try #require(manage("clients")["clients"] as? [[String: String]])
        return Set(list.compactMap { $0["id"] })
    }
    let a = try ClientCredentials(store: MemorySecureStore(), deviceName: "First")
    let b = try ClientCredentials(store: MemorySecureStore(), deviceName: "Second")
    let first = try await pairedBrowser(daemon, using: a)
    let tab = try await pairedBrowser(daemon, using: a, reconnect: first.mac)
    let other = try await pairedBrowser(daemon, using: b)
    #expect(try connected() == [a.clientID, b.clientID])
    let url = try #require(manage("rotate")["url"] as? String)
    let token = try #require(URL(string: url)?.fragment?.dropFirst("pair=".count))
    #expect(String(token) != pairing["code"])
    #expect(try await !other.tools().isEmpty)
    #expect(try manage("disconnect", id: a.clientID)["disconnected"] as? [String] == [a.clientID])
    #expect(try connected() == [b.clientID])
    for session in [first, tab] {
        await #expect(throws: (any Error).self) { _ = try await session.tools() }
    }
    await #expect(throws: (any Error).self) {
        _ = try await pairedBrowser(daemon, using: a, reconnect: first.mac)
    }
    let fresh = try await pairedBrowser(daemon, token: String(token))
    #expect(try connected().count == 2)
    #expect(try (manage("disconnect_all")["disconnected"] as? [String])?.count == 2)
    #expect(try connected().isEmpty)
    await #expect(throws: (any Error).self) { _ = try await fresh.tools() }
    await #expect(throws: (any Error).self) { _ = try await pairedBrowser(daemon) }
    try await daemon.stop()
}

@Test func listingBrowsersNeedsNoApprovalAndAllowAllDoesNotPermitRotation() async throws {
    let daemon = try TestDaemon(arguments: ["--web-api-only", "--web-port", "0", "--session-pair", "--allow", "all"])
    _ = try await daemon.event("pairing")
    let client = try TestMCP(socket: daemon.socket)
    _ = try client.initialize()
    let list = try client.call("manage_browser_clients", arguments: ["action": "clients"])
    #expect(list["isError"] as? Bool != true)
    let denied = try client.call("manage_browser_clients", arguments: ["action": "rotate"])
    #expect(denied["isError"] as? Bool == true)
    try await daemon.stop()
}

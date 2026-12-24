import Foundation
import Testing
import TetherCore
import TetherDaemonCore

@Test func parsesBrowserOptions() throws {
    let plain = try DaemonOptions.parse([], environment: [:])
    #expect(!plain.web && !plain.network && !plain.pair && !plain.keychain)
    #expect(plain.webPort == Tether.identity.remoteBrowserPort)
    #expect(!plain.tailscale)
    for flag in ["--web", "--remote-browser", "--network", "--tailscale", "--pair"] {
        #expect(try DaemonOptions.parse([flag], environment: [:]).web)
    }
    #expect(try DaemonOptions.parse(["--web-port", "0"], environment: [:]).web)
    #expect(try DaemonOptions.parse(["--allow-host", "proxy.example"], environment: [:]).web)

    let options = try DaemonOptions.parse([
        "--web-port", "12345", "--network", "--pair", "--allow-host", "proxy.example,one.example:8443",
        "--allow-host", "other.example", "--keychain",
    ], environment: [:])
    #expect(options.web && options.network && options.pair && options.keychain)
    #expect(!options.tailscale)
    let tailnet = try DaemonOptions.parse(["--tailscale"], environment: [:])
    #expect(tailnet.web && tailnet.tailscale && !tailnet.network)
    #expect(options.webPort == 12345)
    #expect(options.allowedHosts == ["proxy.example", "one.example:8443", "other.example"])
    #expect(throws: DaemonOptionError.self) { try DaemonOptions.parse(["--web-port", "65536"], environment: [:]) }
    #expect(throws: DaemonOptionError.self) {
        try DaemonOptions.parse(["--allow-host", "https://proxy.example"], environment: [:])
    }
}

@Test func browserCaptureIsAnOptionOfItsOwn() throws {
    #expect(try !DaemonOptions.parse([], environment: [:]).browserNetworkCapture)
    let options = try DaemonOptions.parse(["--browser-network-capture"], environment: [:])
    // It does not start the page; it also covers one started later by start_browser_pairing.
    #expect(options.browserNetworkCapture && !options.web && !options.network)
    #expect(try !DaemonOptions.parse(["--network"], environment: [:]).browserNetworkCapture)
}

@Test func browsersUseSavedPasscodesOnlyWithTheirOwnOption() throws {
    #expect(try !DaemonOptions.parse(["--browser-network-capture"], environment: [:]).browserSavedPasscodes)
    let options = try DaemonOptions.parse(["--browser-saved-passcodes"], environment: [:])
    #expect(options.browserSavedPasscodes && !options.web)
    // A Mac that lends its devices to a fleet unlocks none of them.
    #expect(throws: DaemonOptionError.self) {
        try DaemonOptions.parse(["--browser-saved-passcodes", "--hub", "https://fleet.example.com"], environment: ["TETHER_HUB_TOKEN": "thub_host_test"])
    }
}

@Test(arguments: ["start_browser_pairing", "manage_browser_clients", "unlock_device"])
func onlyNamingTheToolBypassesAPromptThatIsNeverRemembered(tool: String) {
    let request = ApprovalRequest(
        client: AgentClient(name: "test"), tool: tool, title: "Sure?",
        askedEveryTime: true, canStopAsking: false
    )
    #expect(DaemonApprovalPolicy(allowAll: true).automaticDecision(for: request) == nil)
    #expect(DaemonApprovalPolicy(allowed: [request.tool]).automaticDecision(for: request) == .allowedEarlier)
}

@Test func servesAnExplicitWebRoot() async throws {
    let root = FileManager.default.temporaryDirectory.appending(path: "tether-web-\(UUID())")
    try FileManager.default.createDirectory(at: root, withIntermediateDirectories: false)
    defer { try? FileManager.default.removeItem(at: root) }
    #expect(throws: DaemonOptionError.self) {
        try DaemonOptions.parse(["--web-root", root.path], environment: [:])
    }
    let page = "<title>Separate browser assets</title>"
    try Data(page.utf8).write(to: root.appending(path: "index.html"))
    #expect(throws: DaemonOptionError.self) {
        try DaemonOptions.parse(["--web-root", root.path, "--web-api-only"], environment: [:])
    }

    let daemon = try TestDaemon(arguments: ["--web-root", root.path, "--web-port", "0", "--pair"])
    let pairing = try await daemon.event("pairing")
    let url = try #require(pairing["url"].flatMap(URL.init(string:)))
    let (body, response) = try await URLSession.shared.data(for: URLRequest(url: url, timeoutInterval: 5))
    #expect((response as? HTTPURLResponse)?.statusCode == 200)
    #expect(String(decoding: body, as: UTF8.self) == page)
    try await daemon.stop()
}

@Test func browserEndpointsAreAvailableWithoutServingFiles() async throws {
    let daemon = try TestDaemon(arguments: ["--web-api-only", "--web-port", "0", "--pair"])
    let pairing = try await daemon.event("pairing")
    let port = try #require(pairing["port"].flatMap(UInt16.init))
    let url = try #require(URL(string: "http://localhost:\(port)/"))

    let (_, page) = try await URLSession.shared.data(for: URLRequest(url: url, timeoutInterval: 5))
    #expect((page as? HTTPURLResponse)?.statusCode == 404)
    let (body, config) = try await URLSession.shared.data(
        for: URLRequest(url: url.appending(path: "config.json"), timeoutInterval: 5)
    )
    #expect((config as? HTTPURLResponse)?.statusCode == 200)
    let settings = try #require(JSONSerialization.jsonObject(with: body) as? [String: Any])
    #expect(settings["hostId"] is String)
    try await daemon.stop()
}

@Test(arguments: [false, true])
func demoServesBrowserAndPairsThroughMCP(session: Bool) async throws {
    let daemon = try TestDaemon(arguments: [
        "--web", "--web-port", "0", session ? "--session-pair" : "--pair", "--allow", "start_browser_pairing",
    ])
    let pairing = try await daemon.event("pairing")
    let port = try #require(pairing["port"].flatMap(UInt16.init))
    let code = try #require(pairing["code"])
    #expect(port != 0)
    if session {
        #expect(code.count == 42)
        #expect(pairing["expires_at"] == nil)
        let first = try await pairedBrowser(daemon)
        first.close()
        let second = try await pairedBrowser(daemon)
        second.close()
    } else {
        #expect(code.count == 6)
        #expect(pairing["expires_at"].flatMap(ISO8601DateFormatter().date(from:)) ?? .distantPast > .now)
    }
    #expect(pairing["url"] == "http://localhost:\(port)/#pair=\(code)")

    let configURL = try #require(URL(string: "http://localhost:\(port)/config.json"))
    let (config, response) = try await URLSession.shared.data(for: URLRequest(url: configURL, timeoutInterval: 5))
    #expect((response as? HTTPURLResponse)?.statusCode == 200)
    #expect(try JSONSerialization.jsonObject(with: config) is [String: Any])

    let client = try TestMCP(socket: daemon.socket)
    _ = try client.initialize()
    let result = try client.call("start_browser_pairing", arguments: ["allow_hosts": ["proxy.example"]])
    #expect(result["isError"] as? Bool != true)
    let content = try #require(result["content"] as? [[String: Any]])
    let pairingText = try #require(content.first?["text"] as? String)
    let actual = try #require(JSONSerialization.jsonObject(with: Data(pairingText.utf8)) as? [String: Any])
    #expect(actual["code"] as? String == code)
    if session {
        #expect(actual["expires_at"] is NSNull)
        #expect(actual["expires_in_seconds"] is NSNull)
    }
    #expect(actual["port"] as? Int == Int(port))
    #expect(actual["allowed_hosts"] as? [String] == ["proxy.example"])

    try await daemon.stop()
    #expect(!FileManager.default.fileExists(atPath: daemon.socket.path))
}

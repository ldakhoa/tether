import Foundation
import Testing
import TetherAgent
import TetherAgentTesting
import TetherCore

/// An `AgentBrowserControl` that records what it was asked and answers as told.
@MainActor
final class RecordingBrowser: AgentBrowserControl {
    private(set) var requests: [AgentBrowserPairingRequest] = []
    var refusal: String?

    func startBrowserPairing(_ request: AgentBrowserPairingRequest) async throws -> AgentBrowserPairing {
        requests.append(request)
        if let refusal { throw AgentAppRefusal(refusal) }
        return AgentBrowserPairing(
            code: "428913",
            expiresAt: Date(timeIntervalSinceNow: 300),
            attemptsLeft: 5,
            localLink: URL(string: "http://localhost:48632/#pair=428913")!,
            port: 48632,
            networkLinks: request.network ? [URL(string: "https://192.0.2.4:48634/#pair=428913")!] : [],
            certificateFingerprint: request.network ? "AB CD" : nil,
            allowedHosts: request.allowHosts,
            turnedOnRemote: true
        )
    }
}

@Suite struct BrowserToolTests {
    private func names(_ client: MCPTestClient) async throws -> [String] {
        try await client.request("tools/list")["tools"]?.array.compactMap { $0["name"]?.string } ?? []
    }

    @Test func theToolIsListedOnlyWithABrowserAndHeadlessToo() async throws {
        let plainFixture = Fixture()
        let plain = try await plainFixture.started()
        defer { plain.close() }
        #expect(try await !names(plain).contains("start_browser_pairing"))

        let browser = RecordingBrowser()
        let fixture = Fixture(options: {
            $0.browser = browser
            $0.headless = true
        })
        let client = try await fixture.started()
        defer { client.close() }
        #expect(try await names(client).contains("start_browser_pairing"))
    }

    @Test func itAsksEveryTimeThenReachesTheApp() async throws {
        let browser = RecordingBrowser()
        let fixture = Fixture(approvals: [.decide(.allowOnce)], options: { $0.browser = browser })
        let client = try await fixture.started()
        defer { client.close() }
        let result = try await client.call(
            "start_browser_pairing",
            ["network": .bool(true), "allow_hosts": .array([.string("mac.example.ts.net")])]
        )
        #expect(!result.isError, "\(result.text)")
        #expect(result.text.contains("http://localhost:48632/#pair=428913"))
        #expect(result.text.contains("https://192.0.2.4:48634/#pair=428913"))
        #expect(result.text.contains("ssh -L 48632:localhost:48632"))
        let asked = try #require(fixture.approvals.requests.first)
        #expect(asked.tool == "start_browser_pairing")
        #expect(asked.askedEveryTime)
        // Never saved: the core marks it not stoppable.
        #expect(!asked.canStopAsking)
        #expect(asked.deviceID == nil)
        let requests = await browser.requests
        #expect(requests == [AgentBrowserPairingRequest(network: true, allowHosts: ["mac.example.ts.net"])])
    }

    @Test func declinedItNeverReachesTheApp() async throws {
        let browser = RecordingBrowser()
        let fixture = Fixture(approvals: [.decide(.deny)], options: { $0.browser = browser })
        let client = try await fixture.started()
        defer { client.close() }
        let result = try await client.call("start_browser_pairing")
        #expect(result.text.hasPrefix("The user declined to "))
        #expect(await browser.requests.isEmpty)
    }

    @Test func theAppsRefusalIsTheAgentsError() async throws {
        let browser = RecordingBrowser()
        await MainActor.run { browser.refusal = "The page's port is in use by another program." }
        let fixture = Fixture(approvals: [.decide(.allowOnce)], options: { $0.browser = browser })
        let client = try await fixture.started()
        defer { client.close() }
        let result = try await client.call("start_browser_pairing")
        #expect(result.isError)
        #expect(result.text.contains("in use by another program"))
    }
}

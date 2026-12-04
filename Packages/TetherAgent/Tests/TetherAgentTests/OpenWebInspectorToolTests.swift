import Foundation
import Testing
import TetherAgent
import TetherCore
import TetherWebInspector
import TetherWebInspectorTesting

/// A window that shows Web Inspector windows: records the page each `open_web_inspector` names.
@MainActor
final class InspectorWindow: AgentWindowControl {
    private(set) var opened: [(DeviceID, String?)] = []

    func perform(_ action: AgentWindowAction, on device: DeviceID) async throws -> String {
        "\(action.rawValue) \(device.rawValue)"
    }

    func openWebInspector(on device: DeviceID, page: String?) async throws -> String {
        opened.append((device, page))
        return "Opened the Web Inspector window “Fixture page — Fake iPhone” for the user."
    }
}

@Suite("open_web_inspector")
struct OpenWebInspectorToolTests {
    private func started(window: (any AgentWindowControl)?, headless: Bool = false) async throws -> (Fixture, MCPTestClient) {
        let service = FakeWebInspectorService()
        _ = WebInspectorTests.fixturePage(service)
        let fixture = Fixture(options: {
            $0.webInspector = service
            $0.window = window
            $0.headless = headless
        })
        _ = try await fixture.phone()
        return (fixture, try await fixture.started())
    }

    @Test func theWebViewReachesTheWindowAndNobodyIsAsked() async throws {
        let window = InspectorWindow()
        let (fixture, client) = try await started(window: window)
        defer { client.close() }
        let result = try await client.call("open_web_inspector", ["device": "FAKE-IPHONE", "page": "Fixture"])
        #expect(!result.isError, "\(result.text)")
        #expect(result.text.contains("Fixture page — Fake iPhone"), "\(result.text)")
        let opened = await window.opened
        #expect(opened.map(\.0) == ["FAKE-IPHONE"])
        #expect(opened.map(\.1) == ["Fixture"])
        #expect(fixture.approvals.requests.isEmpty)
    }

    @Test func aWindowThatCannotShowInspectorsSaysSo() async throws {
        let (fixture, client) = try await started(window: RecordingWindow())
        defer { client.close(); withExtendedLifetime(fixture) {} }
        let result = try await client.call("open_web_inspector", ["device": "FAKE-IPHONE"])
        #expect(result.isError)
        #expect(result.text.contains("cannot show a Web Inspector window"), "\(result.text)")
    }

    @Test func headlessItNeedsTethersWindow() async throws {
        let window = InspectorWindow()
        let (fixture, client) = try await started(window: window, headless: true)
        defer { client.close(); withExtendedLifetime(fixture) {} }
        let result = try await client.call("open_web_inspector", ["device": "FAKE-IPHONE"])
        #expect(result.isError)
        #expect(result.text.contains("window"), "\(result.text)")
        #expect(await window.opened.isEmpty)
    }

    @Test func aQueryPicksThePageOrSaysWhichOnesThereAre() async throws {
        let service = FakeWebInspectorService()
        let fixture = WebInspectorTests.fixturePage(service)
        let safari = service.addPage(
            on: WebInspectorTests.phone, bundleIdentifier: "com.apple.mobilesafari", name: "Safari", pageIdentifier: 3,
            title: "Example Domain", url: "https://example.com/", processID: 200)
        let listing = try await service.listing(on: WebInspectorTests.phone)

        #expect(try WebPageQuery.page("example.com", in: listing).id == safari.id)
        #expect(try WebPageQuery.page(fixture.id, in: listing).id == fixture.id)
        #expect(throws: AgentWindowRefusal.self) { try WebPageQuery.page(nil, in: listing) }
        do {
            _ = try WebPageQuery.page("nothing-like-this", in: listing)
            Issue.record("no error")
        } catch let refusal as AgentWindowRefusal {
            #expect(refusal.message.contains("nothing-like-this") && refusal.message.contains(safari.id), "\(refusal.message)")
        }
        let empty = WebInspectorListing(device: WebInspectorTests.phone, applications: [])
        #expect(throws: AgentWindowRefusal.self) { try WebPageQuery.page(nil, in: empty) }
    }
}

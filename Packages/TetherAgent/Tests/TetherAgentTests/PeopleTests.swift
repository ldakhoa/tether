import Foundation
import Testing
import TetherAgent
import TetherAgentTesting
import TetherCore
import TetherCoreTesting

@Suite("Approvals and handoff")
struct PeopleTests {
    /// A folder that looks like an app bundle.
    private func app(in fixture: Fixture) throws -> URL {
        let app = fixture.folder.appending(path: "Demo.app", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: app, withIntermediateDirectories: true)
        return app
    }

    @Test func installAsksTheSwiftProvider() async throws {
        let fixture = Fixture(approvals: [.decide(.deny), .decide(.allowOnce)])
        let client = try await fixture.started()
        defer { client.close() }
        let app = try app(in: fixture)
        let path = JSON.string(app.path(percentEncoded: false))

        let denied = try await client.call("install_app", ["path": path])
        #expect(denied.isError)
        #expect(denied.text == "The user declined to install Demo.app.", "\(denied.text)")
        #expect(!(try await fixture.phone()).events.contains(.install(app)))

        let approved = try await client.call("install_app", ["path": path])
        #expect(!approved.isError, "\(approved.text)")
        #expect((try await fixture.phone()).events.contains { if case .install = $0 { true } else { false } })

        let requests = fixture.approvals.requests
        #expect(requests.count == 2)
        #expect(requests.first?.title == "Install Demo.app on Fake iPhone?")
        #expect(requests.first?.tool == "install_app")
        #expect(requests.first?.client.name == "swift-tests")
        #expect(requests.first?.deviceID == "FAKE-IPHONE")
        #expect(requests.first?.detail?.contains("wants to install") == true)
    }

    @Test func allowForSessionStopsAsking() async throws {
        let fixture = Fixture(approvals: [.decide(.allowForSession), .decide(.deny)])
        let client = try await fixture.started()
        defer { client.close() }
        for _ in 0..<3 {
            #expect(try await client.call("open_url", ["url": "https://example.com"]).isError == false)
        }
        #expect(fixture.approvals.requests.count == 1)
    }

    @Test func anUnansweredApprovalTimesOut() async throws {
        let fixture = Fixture(approvals: [.wait], approvalTimeout: .milliseconds(300))
        let client = try await fixture.started()
        defer { client.close() }
        let result = try await client.call("open_url", ["url": "https://example.com"])
        #expect(result.isError)
        #expect(result.text.hasPrefix("Nobody answered the request to open https://example.com"), "\(result.text)")
        #expect(await eventually { fixture.approvals.withdrawnCount == 1 })
    }

    @Test func requestUserHandsOverToTheSwiftProvider() async throws {
        let fixture = Fixture(handoff: [.outcome(.done), .outcome(.declined)])
        let client = try await fixture.started()
        defer { client.close() }

        let done = try await client.call("request_user", ["message": "Approve with Face ID", "reason": "authentication", "device": "FAKE-IPHONE"])
        #expect(done.text == "The user says it is done. Take a screenshot or read the UI to see where things are now.")
        let request = try #require(fixture.handoff.requests.first)
        #expect(request.message == "Approve with Face ID")
        #expect(request.reason == .authentication)
        #expect(request.client?.name == "swift-tests")
        #expect(request.deviceID == "FAKE-IPHONE")

        let declined = try await client.call("request_user", ["message": "Pay"])
        #expect(fixture.handoff.requests.last?.deviceID == nil)  // no device named, none implied
        #expect(declined.isError)
        #expect(declined.text.hasPrefix("The user declined to do this."))
    }
}

import Foundation
import Testing
import TetherCore

/// What an approval request carries about being asked every time (`ApprovalRequest`).
@Suite struct ApprovalRequestTests {
    private let agent = AgentClient(name: "Codex")

    @Test func aPlainRequestIsRememberedAndKeyedByItsTool() {
        let request = ApprovalRequest(client: agent, tool: "install_app", title: "Install?")
        #expect(!request.askedEveryTime)
        #expect(!request.canStopAsking)
        #expect(request.actionKey == "install_app")
    }

    @Test func anErasingRequestIsAskedEveryTimeWithNothingToStop() {
        let request = ApprovalRequest(client: agent, tool: "uninstall_app", title: "Uninstall?", erasesData: true)
        #expect(request.askedEveryTime)
        #expect(!request.canStopAsking)
    }

    @Test func aRequestTheCoreMarksCanBeStopped() {
        let request = ApprovalRequest(
            client: agent, tool: "write_app_file", title: "Write?", askedEveryTime: true, actionKey: "write_app_file:source"
        )
        #expect(request.askedEveryTime)
        #expect(request.canStopAsking)
        #expect(request.actionKey == "write_app_file:source")
        #expect(request.tool == "write_app_file")
    }
}

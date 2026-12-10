import Foundation
import Testing
import TetherAgent
import TetherAgentTesting
import TetherCore

/// The tools a paired browser may call, through the server without its socket.
@Suite struct RemoteToolTests {
    @Test func theListIsShortAndEveryNameIsARealTool() {
        let fixture = Fixture()
        let names = fixture.server.remoteTools().map(\.name)
        #expect(names == [
            "describe_ui", "accessibility_audit", "shutdown_device", "go_back", "hide_keyboard", "system_action",
            "list_apps", "launch_app", "terminate_app", "read_logs", "list_crash_reports", "read_crash_report",
            "get_device_settings", "set_device_setting", "set_location", "clear_location", "play_route",
            "set_device_language", "send_push_notification", "set_app_permission", "set_status_bar", "clear_status_bar",
            "start_recording", "stop_recording",
            "list_app_permissions", "set_ca_debug", "simulate_memory_warning", "get_camera_feed", "set_camera_feed",
        ])
        let all = Set(TetherAgentServer.allToolNames)
        #expect(names.allSatisfy(all.contains))
        #expect(all.contains("batch"))
    }

    @Test func anAllowedToolRunsWithoutAskingOrTheSocket() async throws {
        let fixture = Fixture()
        let output = try await fixture.server.callRemoteTool(
            clientID: "browser-1", clientName: "Test Browser", deviceID: "FAKE-IPHONE",
            tool: "launch_app", argumentsJSON: #"{"bundle_id":"com.example.Notes"}"#, timeout: .seconds(10)
        )
        #expect(!output.isError, "\(output.text)")
        #expect(try await fixture.phone().events.contains(.launch("com.example.Notes")))
        #expect(fixture.approvals.requests.isEmpty)

        let tree = try await fixture.server.callRemoteTool(
            clientID: "browser-1", clientName: "Test Browser", deviceID: "FAKE-IPHONE",
            tool: "describe_ui", argumentsJSON: #"{"format":"json"}"#, timeout: .seconds(10)
        )
        let object = try JSONSerialization.jsonObject(with: Data(tree.text.utf8)) as? [String: Any]
        #expect(object?["root"] != nil)
    }

    @Test func batchAndUnlistedToolsAreRefused() async throws {
        let fixture = Fixture()
        for (tool, arguments) in [
            ("batch", #"{"steps":[{"tool":"uninstall_app","arguments":{"bundle_id":"com.example.Notes"}}]}"#),
            ("uninstall_app", #"{"bundle_id":"com.example.Notes"}"#),
            ("evaluate_webview_js", #"{"script":"1"}"#),
            ("paste_text", #"{"text":"hello"}"#),
            ("add_media", #"{"paths":["/tmp/photo.png"]}"#),
            ("set_camera_feed", #"{"source":"mac_camera"}"#),
        ] {
            await #expect(throws: AgentRemoteToolError.self) {
                try await fixture.server.callRemoteTool(
                    clientID: "browser-1", clientName: "Test Browser", deviceID: "FAKE-IPHONE",
                    tool: tool, argumentsJSON: arguments, timeout: .seconds(10)
                )
            }
        }
        do {
            _ = try await fixture.server.callRemoteTool(
                clientID: "browser-1", clientName: "Test Browser", deviceID: "FAKE-IPHONE",
                tool: "launch_app", argumentsJSON: #"{"bundle_id":"com.example.Notes","environment":{"A":"1"}}"#,
                timeout: .seconds(10)
            )
            Issue.record("an argument outside the list ran")
        } catch {
            guard case .refused(let message) = error else { Issue.record("\(error)"); return }
            #expect(message.contains("environment"))
        }
        #expect(fixture.approvals.requests.isEmpty)
    }
}

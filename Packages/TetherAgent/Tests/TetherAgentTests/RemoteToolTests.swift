import Foundation
import Testing
import TetherAgent
import TetherAgentTesting
import TetherCore

/// The tools a paired browser may call, through the server without its socket.
@Suite struct RemoteToolTests {
    @Test func browserAndReplayClearsEachNeedFreshApproval() async throws {
        let fixture = Fixture(approvals: [.decide(.deny), .decide(.deny), .decide(.allowOnce)])
        await fixture.registry.refresh()
        let phone = try await fixture.phone()
        await #expect(throws: AgentRemoteToolError.self) {
            try await fixture.server.callRemoteTool(
                clientID: "browser", clientName: "Test Browser", deviceID: "FAKE-IPHONE",
                tool: "clear_app_data", argumentsJSON: #"{"bundle_id":"com.example.Notes"}"#, timeout: .seconds(10))
        }
        func replay(_ mode: String) async throws -> String {
            try await fixture.server.replayStep(
                clientID: "browser", clientName: "Test Browser", deviceID: "FAKE-IPHONE",
                argumentsJSON: #"{"mode":"\#(mode)","step":{"clear_state":"com.example.Notes"}}"#, permitted: { true })
        }
        #expect(try await replay("check").contains(#""status":"ready""#))
        #expect(fixture.approvals.requests.count == 1)
        #expect(try await replay("match").contains(#""status":"failed""#))
        #expect(phone.events.isEmpty)
        #expect(try await replay("verify").contains(#""status":"passed""#))
        #expect(phone.events == [.clearAppData("com.example.Notes")])
        #expect(fixture.approvals.requests.count == 3)
        #expect(fixture.approvals.requests.allSatisfy { $0.erasesData && $0.tool == "clear_app_data" })
    }

    @Test func cancelDuringClearWithdrawsTheApprovalWithoutActing() async throws {
        let fixture = Fixture(approvals: [.wait])
        await fixture.registry.refresh()
        let task = Task {
            try await fixture.server.replayStep(
                clientID: "browser", clientName: "Test Browser", deviceID: "FAKE-IPHONE",
                argumentsJSON: #"{"mode":"verify","step":{"clear_state":"com.example.Notes"}}"#, permitted: { true })
        }
        #expect(await eventually { fixture.approvals.requests.count == 1 })
        task.cancel()
        #expect(await eventually(.seconds(2)) { fixture.approvals.withdrawnCount == 1 })
        await #expect(throws: (any Error).self) { try await task.value }
        #expect(try await fixture.phone().events.isEmpty)
    }

    @Test func replayUsesTheBoundDeviceAndRequiresCurrentPermission() async throws {
        let fixture = Fixture()
        let app = "com.example.Notes"
        let arguments = #"{"step":{"launch":"com.example.Notes"},"mode":"verify"}"#
        do {
            _ = try await fixture.server.replayStep(
                clientID: "browser", clientName: "Test Browser", deviceID: "FAKE-IPHONE", argumentsJSON: arguments,
                permitted: { false })
            Issue.record("Expected denied access")
        } catch { #expect(error == .cancelled) }
        #expect(try await !fixture.phone().events.contains(.launch(app)))
        let result = try await fixture.server.replayStep(
            clientID: "browser", clientName: "Test Browser", deviceID: "FAKE-IPHONE", argumentsJSON: arguments,
            permitted: { true })
        #expect(result.contains(#""status":"passed""#))
        #expect(try await fixture.phone().events.contains(.launch(app)))
    }

    @Test func cancellingWhileWaitingForATargetWithdrawsReplay() async throws {
        let fixture = Fixture()
        await fixture.registry.refresh()
        let task = Task {
            try await fixture.server.replayStep(
                clientID: "browser", clientName: "Test Browser", deviceID: "FAKE-IPHONE",
                argumentsJSON: #"{"step":{"tap":{"id":"unavailable"}},"mode":"verify"}"#, permitted: { true })
        }
        try await Task.sleep(for: .milliseconds(100))
        task.cancel()
        do {
            _ = try await task.value
            Issue.record("Expected cancellation")
        } catch {
            let failure = error as? AgentRemoteToolError
            #expect(failure == .cancelled, "Received \(error)")
        }
    }

    @Test func theListIsShortAndEveryNameIsARealTool() {
        let fixture = Fixture()
        let names = fixture.server.remoteTools().filter(\.takesDevice).map(\.name)
        #expect(names == [
            "describe_ui", "accessibility_audit", "assert_ui", "set_slider", "scroll", "drag", "press_key", "type_text",
            "shutdown_device", "boot_device", "restart_device", "describe_simulator", "build_shared_cache", "erase_device", "edit_emulator",
            "clone_simulator", "erase_simulator", "simulate_biometric", "set_radio", "set_time_zone", "split_view",
            "clear_app_data", "list_notifications", "clear_notifications", "gesture", "fold_timeline", "duplicate_emulator",
            "rename_simulator", "delete_simulator", "wipe_emulator_data", "go_back", "hide_keyboard", "toggle_keyboard", "copy_selection", "press_button", "system_action", "rotate_crown",
            "list_apps", "launch_app", "terminate_app", "open_url", "uninstall_app", "read_logs", "list_crash_reports", "read_crash_report",
            "get_device_settings", "set_device_setting", "set_location", "clear_location", "play_route",
            "set_device_language", "send_push_notification", "set_app_permission", "set_status_bar", "clear_status_bar",
            "start_recording", "stop_recording",
            "list_app_permissions", "set_ca_debug", "simulate_memory_warning", "incoming_call", "incoming_sms",
            "get_camera_feed", "set_camera_feed", "get_foreground_app",
            "get_user_defaults",
            "list_app_files", "read_app_file", "list_emulator_snapshots", "save_emulator_snapshot",
            "paste_text", "get_pasteboard",
            "list_reviews", "get_review", "save_review",
        ])
        let hostTools = fixture.server.remoteTools().filter { !$0.takesDevice }.map(\.name)
        #expect(hostTools == ["list_simulator_models", "create_simulator"])
        let all = Set(TetherAgentServer.allToolNames)
        #expect((names + hostTools).allSatisfy(all.contains))
        #expect(all.contains("batch"))
    }

    @Test func nativeInspectorUsesTheLiveToolPipelineForChecksAndInput() async throws {
        let fixture = Fixture()
        let session = try await fixture.phone()
        let service = LiveAccessibilityService(server: fixture.server)
        let execute = try #require(service.elementAction)
        let id = session.device.id
        let target = UIElement(role: "Button", label: "Save", frame: CGRect(x: 12, y: 80, width: 140, height: 42))
        session.setUITree(UIElement(role: "Application", frame: CGRect(x: 0, y: 0, width: 402, height: 874), children: [target]))
        let checked = try await execute(id, .check(element: "Save", role: "Button", predicate: "enabled"))
        #expect(checked.contains("Verified"))
        let scrolled = try await execute(id, .scroll(element: "Save", role: "Button", direction: "down", inside: ""))
        #expect(scrolled.contains("0 drags"))
        await #expect(throws: (any Error).self) {
            try await execute(id, .check(element: "Save", role: "Button", predicate: "disabled"))
        }
        let typed = try await execute(id, .type("Café", layout: "fr"))
        #expect(!typed.contains("Café"))
        _ = try await execute(id, .keys("cmd+a tab"))
        #expect(session.events.contains { if case .key = $0 { true } else { false } })
        #expect(fixture.approvals.requests.isEmpty)
    }

    @Test func historyHonorsTheSessionThroughTheBridge() async throws {
        let fixture = Fixture()
        let phone = try await fixture.phone()
        let since = Date().addingTimeInterval(-10)
        let date = since.addingTimeInterval(5)
        var unknown = LogEntry(date: date, process: "Notes", message: "undated")
        unknown.dateIsEstimated = true
        phone.setLogs([
            LogEntry(date: since.addingTimeInterval(-5), process: "Notes", message: "earlier"),
            LogEntry(date: date, process: "Notes", message: "current"), unknown,
        ])
        var report = DiagnosticReport(id: "unknown", kind: .crash, name: "unknown.ips", processName: "Notes", date: date)
        report.dateIsEstimated = true
        phone.setReports([
            DiagnosticReport(id: "old", kind: .crash, name: "old.ips", processName: "Notes", date: since.addingTimeInterval(-5)),
            DiagnosticReport(id: "new", kind: .crash, name: "new.ips", processName: "Notes", date: date), report,
        ])
        func read(_ tool: String, _ args: String, after start: Date?) async throws -> String {
            try await fixture.server.callRemoteTool(
                clientID: "browser-1", clientName: "Test Browser", deviceID: "FAKE-IPHONE",
                tool: tool, argumentsJSON: args, timeout: .seconds(10), sessionSince: start
            ).text
        }
        let logs = try await read("read_logs", #"{"last_seconds":86400}"#, after: since)
        #expect(logs.contains("current"))
        #expect(!logs.contains("earlier"))
        #expect(!logs.contains("undated"))
        let reports = try await read("list_crash_reports", #"{"format":"json"}"#, after: since)
        #expect(reports.contains("new.ips"))
        #expect(!reports.contains("old.ips"))
        #expect(!reports.contains("unknown.ips"))
        await #expect(throws: AgentRemoteToolError.self) {
            try await read("read_crash_report", #"{"id":"old"}"#, after: since)
        }
        let all = try await read("read_logs", "{}", after: nil)
        #expect(all.contains("earlier"))
        #expect(all.contains("undated"))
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

    @Test func aBrowserListsSimulatorModelsAndCreatesOneOnTheMacWithoutADevice() async throws {
        let fixture = Fixture()
        let models = try await fixture.server.callRemoteTool(
            clientID: "browser-1", clientName: "Test Browser", deviceID: "",
            tool: "list_simulator_models", argumentsJSON: #"{"format":"json"}"#, timeout: .seconds(10)
        )
        #expect(!models.isError, "\(models.text)")
        let object = try #require(try JSONSerialization.jsonObject(with: Data(models.text.utf8)) as? [String: Any])
        let entries = try #require(object["models"] as? [[String: Any]])
        let iPhone17 = try #require(entries.first { $0["name"] as? String == "iPhone 17" })
        #expect(iPhone17["runtimes"] as? [String] == ["fake.ios-27-0", "fake.ios-26-3"])
        let runtimes = try #require(object["runtimes"] as? [[String: Any]])
        #expect(runtimes.compactMap { $0["version"] as? String } == ["27.0", "26.3"])

        let created = try await fixture.server.callRemoteTool(
            clientID: "browser-1", clientName: "Test Browser", deviceID: "",
            tool: "create_simulator", argumentsJSON: #"{"name":"Made In A Browser","model":"iPhone 17","os_version":"26.3"}"#,
            timeout: .seconds(10)
        )
        #expect(!created.isError, "\(created.text)")
        #expect(created.text.contains("FAKE-NEW-1"), "\(created.text)")
        let made = try #require(await fixture.registry.devices().first { $0.name == "Made In A Browser" })
        #expect(made.osVersion == "26.3")
        #expect(fixture.approvals.requests.isEmpty)
    }

    @Test func aToolOnTheMacRefusesADeviceAndADeviceToolStillNeedsOne() async throws {
        let fixture = Fixture()
        for (device, tool, arguments) in [
            ("FAKE-IPHONE", "create_simulator", #"{"name":"A","model":"iPhone 17"}"#),
            ("", "create_simulator", #"{"name":"A","model":"iPhone 17","temporary":true}"#),
            ("", "create_simulator", #"{"name":"A\nB","model":"iPhone 17"}"#),
            ("", "launch_app", #"{"bundle_id":"com.example.Notes"}"#),
        ] {
            await #expect(throws: AgentRemoteToolError.self, "\(tool) on '\(device)' \(arguments)") {
                try await fixture.server.callRemoteTool(
                    clientID: "browser-1", clientName: "Test Browser", deviceID: device,
                    tool: tool, argumentsJSON: arguments, timeout: .seconds(10)
                )
            }
        }
        #expect(await fixture.registry.devices().contains { $0.name == "A" } == false)
    }

    @Test func uninstallAndDataResetAskThePerson() async throws {
        let fixture = Fixture(approvals: [.decide(.deny), .decide(.allowOnce)])
        #expect(fixture.server.remoteTools(networkCapture: true).filter(\.asksThePerson).map(\.name) == ["clear_app_data", "uninstall_app"])

        await #expect(throws: AgentRemoteToolError.failed("The uninstall was declined on the host Mac.")) {
            try await uninstall(fixture)
        }
        #expect(try await !fixture.phone().events.contains(.uninstall("com.example.Notes")))

        let output = try await uninstall(fixture)
        #expect(!output.isError, "\(output.text)")
        #expect(try await fixture.phone().events.contains(.uninstall("com.example.Notes")))
        #expect(fixture.approvals.requests.map(\.detail) == Array(repeating: "Test Browser wants to remove the app and its data.", count: 2))
    }

    @Test func cancellingTheUninstallWithdrawsTheQuestion() async throws {
        let fixture = Fixture(approvals: [.wait])
        let call = Task { try await uninstall(fixture) }
        #expect(await eventually { fixture.approvals.requests.count == 1 })
        call.cancel()
        #expect(await eventually(.seconds(2)) { fixture.approvals.withdrawnCount == 1 })
        await #expect(throws: (any Error).self) { try await call.value }
        #expect(try await !fixture.phone().events.contains(.uninstall("com.example.Notes")))
    }

    private func uninstall(_ fixture: Fixture) async throws -> AgentRemoteToolOutput {
        try await fixture.server.callRemoteTool(
            clientID: "browser-1", clientName: "Test Browser", deviceID: "FAKE-IPHONE",
            tool: "uninstall_app", argumentsJSON: #"{"bundle_id":"com.example.Notes"}"#, timeout: .seconds(10)
        )
    }

    @Test func batchAndUnlistedToolsAreRefused() async throws {
        let fixture = Fixture()
        for (tool, arguments) in [
            ("batch", #"{"steps":[{"tool":"uninstall_app","arguments":{"bundle_id":"com.example.Notes"}}]}"#),
            ("evaluate_webview_js", #"{"script":"1"}"#),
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

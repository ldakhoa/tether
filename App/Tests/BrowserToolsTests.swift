import Foundation
import Network
import Testing
import TetherAgent
import TetherCore
import TetherCoreTesting
import TetherHost
import TetherRemoteHost
import TetherRemoteKit
@testable import Tether
@testable import TetherRemoteClient

/// The debugging tools a paired browser calls, run by the real core through `AgentToolRunner`:
/// the list holds real tools, nothing outside it runs, and a call never asks the person. Installing
/// an app a browser uploaded is not one of them, and does ask.
@MainActor
@Suite(.serialized, .timeLimit(.minutes(1)))
struct BrowserToolsTests {
    /// The tools the browser panel uses. Each must stay a tool of the core's catalog.
    static let listed = [
        "describe_ui", "accessibility_audit", "assert_ui", "set_slider", "scroll", "drag", "press_key", "type_text",
        "shutdown_device", "boot_device", "restart_device", "describe_simulator", "build_shared_cache", "erase_device", "edit_emulator",
        "clone_simulator", "erase_simulator",
        "simulate_biometric", "set_radio", "set_time_zone", "split_view", "clear_app_data",
        "list_notifications", "clear_notifications", "gesture", "fold_timeline", "duplicate_emulator",
        "rename_simulator", "delete_simulator", "wipe_emulator_data", "go_back", "hide_keyboard", "toggle_keyboard", "copy_selection", "press_button", "system_action", "rotate_crown",
        "list_apps", "launch_app", "terminate_app", "open_url", "uninstall_app", "read_logs", "list_crash_reports", "read_crash_report",
        "get_device_settings", "set_device_setting", "set_location", "clear_location", "play_route",
        "set_device_language", "send_push_notification", "set_app_permission", "set_status_bar", "clear_status_bar",
        "start_recording", "stop_recording",
        "list_app_permissions", "set_ca_debug", "simulate_memory_warning", "incoming_call", "incoming_sms",
        "get_camera_feed", "set_camera_feed", "get_foreground_app",
        "get_user_defaults", "list_app_files", "read_app_file",
        "list_emulator_snapshots", "save_emulator_snapshot",
        "paste_text", "get_pasteboard",
        "list_reviews", "get_review", "save_review",
    ]
    /// The tools that act on the Mac rather than a device (the New Simulator sheet), after `listed`.
    static let onTheMac = ["list_simulator_models", "create_simulator"]

    /// An agent server over fake devices, never started (the browser's calls do not need its
    /// socket), with its folders and socket in a scratch folder.
    @MainActor
    private struct Fixture {
        let folder: URL
        let backend = FakeBackend()
        let registry: DeviceRegistry
        let approvals: ApprovalCenter
        let server: TetherAgentServer
        let runner: AgentToolRunner

        init() async {
            approvals = ApprovalCenter()
            folder = FileManager.default.temporaryDirectory.appending(path: "tether-remote-tools-\(UUID().uuidString)")
            registry = DeviceRegistry(backends: [backend])
            await registry.start()
            await registry.refresh()
            server = TetherAgentServer(
                registry: registry, approvals: approvals, socketURL: folder.appending(path: "mcp.sock"), serverVersion: "test",
                options: TetherAgentServer.Options(
                    screenshotsFolder: folder.appending(path: "Screenshots"), downloadsFolder: folder.appending(path: "Downloads"),
                    derivedDataFolder: folder.appending(path: "Derived"), cachesFolder: folder.appending(path: "Caches")
                )
            )
            runner = AgentToolRunner(server: server)
        }

        func call(_ tool: String, _ arguments: String = "{}", on deviceID: String = "FAKE-IPHONE") async throws -> RemoteToolOutput {
            try await runner.call(RemoteToolCall(
                clientID: "browser-1", clientName: "Test Browser", deviceID: deviceID, tool: tool, argumentsJSON: arguments
            ))
        }

        func phoneEvents() async throws -> [FakeSession.Event] {
            _ = try await registry.session(for: "FAKE-IPHONE")
            return try #require(backend.fakeSession(for: "FAKE-IPHONE")).events
        }

        func cleanUp() {
            try? FileManager.default.removeItem(at: folder)
        }
    }

    @Test func everyListedNameIsARealToolTheCoreOffers() async {
        let fixture = await Fixture()
        defer { fixture.cleanUp() }
        let catalog = Set(TetherAgentServer.allToolNames)
        for name in Self.listed + Self.onTheMac {
            #expect(catalog.contains(name), "\(name) is no longer a tool")
        }
        #expect(await fixture.runner.tools().map(\.name) == Self.listed + Self.onTheMac)
        #expect(await fixture.runner.hostTools() == Set(Self.onTheMac))
    }

    @Test func aSimulatorIsMadeOnTheMacWithNoDeviceAndNotWithOne() async throws {
        let fixture = await Fixture()
        defer { fixture.cleanUp() }
        let created = try await fixture.call(
            "create_simulator", #"{"name":"Made In A Browser","model":"iPhone 17"}"#, on: "")
        #expect(!created.isError, "\(created.text)")
        #expect(await fixture.registry.devices().contains { $0.name == "Made In A Browser" })
        await #expect(throws: RemoteToolRefusal.self) {
            try await fixture.call("create_simulator", #"{"name":"Named","model":"iPhone 17"}"#)
        }
        await #expect(throws: RemoteToolRefusal.self) {
            try await fixture.call("list_apps", #"{"format":"json"}"#, on: "")
        }
        #expect(fixture.approvals.requests.isEmpty)
    }

    @Test func aListedToolRunsWithoutAsking() async throws {
        let fixture = await Fixture()
        defer { fixture.cleanUp() }
        let apps = try await fixture.call("list_apps", #"{"format":"json","include_system":true}"#)
        let object = try #require(try JSONSerialization.jsonObject(with: Data(apps.text.utf8)) as? [String: Any])
        let ids = (object["apps"] as? [[String: Any]])?.compactMap { $0["bundleId"] as? String } ?? []
        #expect(ids.contains("com.example.Notes"))

        _ = try await fixture.call("launch_app", #"{"bundle_id":"com.example.Notes"}"#)
        #expect(try await fixture.phoneEvents().contains(.launch("com.example.Notes")))
        #expect(fixture.approvals.requests.isEmpty)
    }

    /// The page asks its own person first, so the person at the Mac is not asked again; a real
    /// device is still refused by the tool.
    @Test func aBrowserDeletesASimulatorWithoutAskingTheMac() async throws {
        let fixture = await Fixture()
        defer { fixture.cleanUp() }
        let deleted = try await fixture.call("delete_simulator", on: "FAKE-IPAD")
        #expect(!deleted.isError, "\(deleted.text)")
        await fixture.registry.refresh()
        #expect(await !fixture.registry.devices().contains { $0.id == "FAKE-IPAD" })
        let phone = try? await fixture.call("delete_simulator", on: "FAKE-PHONE")
        #expect(phone == nil || phone?.isError == true)
        #expect(fixture.approvals.requests.isEmpty)
    }

    @Test func anUnlistedToolAndBatchAreRefusedBeforeTheDevice() async throws {
        let fixture = await Fixture()
        defer { fixture.cleanUp() }
        for (tool, arguments) in [
            ("batch", #"{"steps":[{"tool":"uninstall_app","arguments":{"bundle_id":"com.example.Notes"}}]}"#),
            ("reset_keychain", "{}"),
            ("evaluate_webview_js", #"{"script":"1"}"#),
            ("write_app_file", #"{"bundle_id":"com.example.Notes","path":"a","content":"b"}"#),
            ("set_user_default", #"{"bundle_id":"com.example.Notes","key":"a","value":1}"#),
            ("delete_user_default", #"{"bundle_id":"com.example.Notes","key":"a"}"#),
            ("download_app_data", #"{"bundle_id":"com.example.Notes"}"#),
            ("load_emulator_snapshot", #"{"name":"Signed in"}"#),
            ("delete_emulator_snapshot", #"{"name":"Signed in"}"#),
        ] {
            do {
                _ = try await fixture.call(tool, arguments)
                Issue.record("\(tool) ran")
            } catch let refusal as RemoteToolRefusal {
                #expect(refusal.message.contains("not one of the tools"), "\(tool): \(refusal.message)")
            }
        }
        // A listed tool cannot be stretched with an argument outside its list.
        await #expect(throws: RemoteToolRefusal.self) {
            try await fixture.call("launch_app", #"{"bundle_id":"com.example.Notes","environment":{"DYLD_INSERT_LIBRARIES":"/x"}}"#)
        }
        await #expect(throws: RemoteToolRefusal.self) {
            try await fixture.call("shutdown_device", #"{"wipe_data":true}"#)
        }
        #expect(fixture.backend.wiped.isEmpty)
        #expect(try await fixture.phoneEvents().isEmpty)
        #expect(fixture.approvals.requests.isEmpty)
    }

    @Test func networkCaptureNeedsItsOwnSettingAndANetworkService() async throws {
        let fixture = await Fixture()
        defer { fixture.cleanUp() }
        // The core refuses a network call the host did not mark as allowed.
        do {
            _ = try await fixture.call("network_status")
            Issue.record("network_status ran")
        } catch let refusal as RemoteToolRefusal {
            #expect(refusal.message.contains("Allow Network Capture in the Browser"), "\(refusal.message)")
        }
        // Allowed, a server without a network service (as `tether serve`) still has none.
        do {
            _ = try await fixture.runner.call(RemoteToolCall(
                clientID: "browser-1", clientName: "Test Browser", deviceID: "FAKE-IPHONE", tool: "network_start",
                argumentsJSON: "{}", allowsNetworkCapture: true
            ))
            Issue.record("network_start ran")
        } catch let refusal as RemoteToolRefusal {
            #expect(refusal.message.contains("not available"), "\(refusal.message)")
        }
        #expect(fixture.approvals.requests.isEmpty)
    }

    @Test(arguments: [ApprovalDecision.allowOnce, .deny])
    func installingAnUploadedAppAsksThePersonAtTheMac(decision: ApprovalDecision) async throws {
        let fixture = await Fixture()
        defer { fixture.cleanUp() }
        try FileManager.default.createDirectory(at: fixture.folder, withIntermediateDirectories: true)
        let file = fixture.folder.appending(path: "Sample.ipa")
        try Data("PK".utf8).write(to: file)

        let install = Task {
            try await fixture.runner.installUploadedApp(
                clientID: "browser-1", clientName: "Test Browser", deviceID: "FAKE-IPHONE", file: file)
        }
        while fixture.approvals.current == nil { try await Task.sleep(for: .milliseconds(5)) }
        let request = try #require(fixture.approvals.current)
        #expect(request.tool == "install_app")
        #expect(request.title.contains("Sample.ipa") && request.title.contains("Fake iPhone"), "\(request.title)")
        // The file is named without the folder the host keeps it in, and said to be the browser's.
        #expect(request.detail == "Test Browser wants to install Sample.ipa, a file it sent from the browser.")
        fixture.approvals.resolve(request.id, with: decision)

        if decision == .deny {
            await #expect(throws: (any Error).self) { try await install.value }
        } else {
            try await install.value
        }
        let installed = try await fixture.phoneEvents().contains { event in
            if case .install(let url) = event { url.lastPathComponent == "Sample.ipa" } else { false }
        }
        #expect(installed == (decision != .deny))
    }

    @Test(arguments: ["uninstall_app", "clear_app_data"], [ApprovalDecision.allowOnce, .deny])
    func removingAppDataAsksThePersonAtTheMac(tool: String, decision: ApprovalDecision) async throws {
        let fixture = await Fixture()
        defer { fixture.cleanUp() }
        // The host gives both calls time for the person to answer.
        #expect(await fixture.runner.askingTools() == ["uninstall_app", "clear_app_data"])

        let operation = Task {
            try await fixture.call(tool, #"{"bundle_id":"com.example.Notes"}"#, on: "FAKE-IPHONE")
        }
        defer { operation.cancel() }
        let deadline = ContinuousClock.now + .seconds(5)
        while fixture.approvals.current == nil && ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(5))
        }
        let request = try #require(fixture.approvals.current)
        #expect(request.tool == tool)
        #expect(request.title.contains("com.example.Notes") && request.title.contains("Fake iPhone"))
        if tool == "uninstall_app" {
            #expect(request.detail == "Test Browser wants to remove the app and its data.")
        } else {
            #expect(request.detail?.contains("Test Browser wants to stop the app") == true)
            #expect(request.detail?.contains("The app stays installed.") == true)
        }
        fixture.approvals.resolve(request.id, with: decision)

        if decision == .deny {
            await #expect(throws: RemoteToolRefusal.self) { try await operation.value }
        } else {
            #expect(try await !operation.value.isError)
        }
        let events = try await fixture.phoneEvents()
        #expect(events.contains(.uninstall("com.example.Notes")) == (tool == "uninstall_app" && decision != .deny))
        #expect(events.contains(.clearAppData("com.example.Notes")) == (tool == "clear_app_data" && decision != .deny))
    }

    @Test func aPairedBrowserCallsTheCoreThroughTheRealServer() async throws {
        let fixture = await Fixture()
        defer { fixture.cleanUp() }
        let service = RemoteBrowserLiveServerTests.liveService(registry: fixture.registry, toolRunner: fixture.runner)
        let model = RemoteModel(service: service, store: nil)
        defer { model.stop() }
        let pairing = try await model.startBrowserPairing()
        let port = try #require(pairing.link.port.flatMap { UInt16(exactly: $0) })
        let credentials = try ClientCredentials(store: MemorySecureStore(), deviceName: "Test Browser")
        let session = try await RemoteSession.open(
            endpoint: .hostPort(host: "127.0.0.1", port: try #require(NWEndpoint.Port(rawValue: port))),
            connection: try RemoteClientConnection.pair(config: credentials.config, code: pairing.code),
            credentials: credentials, timeout: .seconds(10), channel: RemoteBrowserLiveServerTests.webSocketChannel(port: port)
        )
        defer { session.close() }

        // The host adds that it takes app files, which is not a tool to call.
        #expect(try await session.tools().map(\.name) == Self.listed + Self.onTheMac + ["install_uploaded_app", "flow_step"])
        let tree = try await session.callTool("describe_ui", on: "FAKE-IPHONE", argumentsJSON: #"{"format":"json"}"#)
        let object = try JSONSerialization.jsonObject(with: Data(tree.text.utf8)) as? [String: Any]
        #expect(object?["root"] != nil)
        let step = #"{"mode":"verify","step":{"visible":{"id":"sign-in"}}}"#
        let verified = try await session.callTool("flow_step", on: "FAKE-IPHONE", argumentsJSON: step)
        #expect(verified.text.contains(#""status":"passed""#))
        await #expect(throws: RemoteSessionError.self) {
            try await session.callTool("flow_step", on: "FAKE-PHONE", argumentsJSON: step)
        }
        let reportList = try await session.callTool(
            "list_crash_reports", on: "FAKE-IPHONE", argumentsJSON: #"{"format":"json","kind":"crash"}"#
        )
        let encodedList = try JSONSerialization.jsonObject(with: Data(reportList.text.utf8)) as? [String: [[String: Any]]]
        let id = try #require(encodedList?["reports"]?.first?["id"] as? String)
        let readArguments = try JSONSerialization.data(withJSONObject: ["format": "json", "id": id])
        let report = try await session.callTool(
            "read_crash_report", on: "FAKE-IPHONE", argumentsJSON: String(decoding: readArguments, as: UTF8.self)
        )
        let encodedReport = try JSONSerialization.jsonObject(with: Data(report.text.utf8)) as? [String: Any]
        #expect((encodedReport?["summary"] as? String)?.contains("EXC_BREAKPOINT") == true)

        _ = try await session.callTool(
            "set_device_setting", on: "FAKE-IPHONE", argumentsJSON: #"{"setting":"appearance","value":"dark"}"#
        )
        let updatedSettings = try await session.callTool(
            "get_device_settings", on: "FAKE-IPHONE", argumentsJSON: #"{"format":"json"}"#
        )
        let snapshot = try JSONSerialization.jsonObject(with: Data(updatedSettings.text.utf8)) as? [String: Any]
        let settings = snapshot?["settings"] as? [String: [String: Any]]
        #expect(settings?["appearance"]?["value"] as? String == "dark")
        #expect(fixture.approvals.requests.isEmpty)
        do {
            _ = try await session.callTool("batch", on: "FAKE-IPHONE", argumentsJSON: #"{"steps":[]}"#)
            Issue.record("batch ran")
        } catch RemoteSessionError.failed(let error) {
            #expect(error.message.contains("not one of the tools"))
        }

        // Settings ▸ Remote turns the panel off: the list empties and calls are refused.
        model.setAllowsBrowserTools(false)
        #expect(try await session.tools().isEmpty)
        await #expect(throws: RemoteSessionError.self) {
            try await session.callTool("flow_step", on: "FAKE-IPHONE", argumentsJSON: step)
        }
        await #expect(throws: RemoteSessionError.self) {
            try await session.callTool(
                "set_device_setting", on: "FAKE-IPHONE", argumentsJSON: #"{"setting":"appearance","value":"light"}"#
            )
        }
    }
}

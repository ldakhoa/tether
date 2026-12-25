import Foundation
import Testing
import TetherAgent
import TetherAgentTesting
import TetherCore
import TetherCoreTesting

@Suite("Server")
struct ServerTests {
    @Test func handshakeAndToolList() async throws {
        let fixture = Fixture()
        try await fixture.server.start()
        let client = try MCPTestClient(socket: fixture.socketURL)
        let result = try await client.initialize()
        #expect(result["serverInfo"]?["name"] == "tether")
        #expect(result["serverInfo"]?["version"] == "test")
        #expect(result["capabilities"]?["tools"] != nil)
        #expect(result["instructions"]?.string?.contains("describe_ui") == true)

        let tools = try await client.request("tools/list")["tools"]?.array ?? []
        let names = Set(tools.compactMap { $0["name"]?.string })
        for name in [
            "list_devices", "screenshot", "tap", "double_tap", "pinch", "drag", "swipe", "fill", "batch",
            "system_action", "save_screenshot", "start_recording", "stop_recording", "list_crash_reports",
            "read_crash_report", "read_logs", "download_app_data", "list_schemes", "build_and_run", "build_history",
            "get_user_defaults", "set_user_default", "delete_user_default", "request_user", "unlock_device",
            "set_device_language", "list_app_files", "read_app_file", "write_app_file",
            "list_app_permissions", "set_ca_debug", "simulate_memory_warning", "add_media", "paste_text", "get_pasteboard", "get_camera_feed", "list_cameras",
        ] {
            #expect(names.contains(name), "missing \(name)")
        }
        for tool in tools {
            #expect(tool["inputSchema"]?["type"] == "object", "\(tool["name"]?.string ?? "?")")
        }
        let openURL = try #require(tools.first { $0["name"] == "open_url" })
        #expect(openURL["description"]?.string?.contains("after the user approves") == true)
        client.close()
        await fixture.server.stop()
    }

    @Test func aHeadlessServerTellsAgentsNobodySeesAMirror() async throws {
        let plain = Fixture()
        try await plain.server.start()
        let plainClient = try MCPTestClient(socket: plain.socketURL)
        let plainText = try await plainClient.initialize()["instructions"]?.string ?? ""
        #expect(!plainText.contains("headless"))
        plainClient.close()
        await plain.server.stop()

        let headless = Fixture(options: { $0.headless = true })
        try await headless.server.start()
        let client = try MCPTestClient(socket: headless.socketURL)
        let text = try await client.initialize()["instructions"]?.string ?? ""
        #expect(text.hasSuffix(plainText))
        #expect(text.contains("Tether is running headless"))
        #expect(text.contains("call screenshot and show the person"))
        client.close()
        await headless.server.stop()
    }

    @Test func statusAndActivityStreams() async throws {
        let fixture = Fixture()
        let statuses = Collector(fixture.server.statusUpdates())
        let activities = Collector(fixture.server.activity())
        #expect(await eventually { statuses.all == [.stopped] })
        #expect(fixture.server.status == .stopped)

        let client = try await fixture.started()
        #expect(await eventually { statuses.all.last == .running(clientCount: 1) })
        #expect(statuses.all.contains(.running(clientCount: 0)))
        #expect(fixture.server.status == .running(clientCount: 1))

        _ = try await client.call("tap", ["label": "Sign In"])
        #expect(await eventually { activities.all.count == 2 })
        let (started, finished) = (activities.all[0], activities.all[1])
        #expect(started.id == finished.id)
        #expect(started.outcome == .running)
        #expect(finished.outcome == .succeeded)
        #expect(started.tool == "tap")
        #expect(finished.summary == "Tap \"Sign In\" at (201, 295)")
        #expect(finished.client.name == "swift-tests")
        #expect(finished.client.version == "1.0")
        #expect(finished.deviceID == "FAKE-IPHONE")
        #expect(finished.finishedAt != nil)

        // A second agent is a second client, with its own id.
        let other = try await fixture.connect(name: "other-agent")
        #expect(await eventually { fixture.server.status == .running(clientCount: 2) })
        _ = try await other.call("list_devices")
        #expect(await eventually { activities.all.count == 4 })
        #expect(activities.all[3].client.name == "other-agent")
        #expect(activities.all[3].client.id != finished.client.id)

        client.close()
        other.close()
        #expect(await eventually { statuses.all.last == .running(clientCount: 0) })
        await fixture.server.stop()
        #expect(await eventually { statuses.all.last == .stopped })
    }

    @Test func stopStartAndRestart() async throws {
        let fixture = Fixture()
        let client = try await fixture.started()
        try await fixture.server.start()  // already running: nothing happens
        #expect(FileManager.default.fileExists(atPath: fixture.socketURL.path(percentEncoded: false)))

        await fixture.server.stop()
        #expect(fixture.server.status == .stopped)
        #expect(await eventually { client.isClosed })
        #expect(!FileManager.default.fileExists(atPath: fixture.socketURL.path(percentEncoded: false)))
        #expect(throws: (any Error).self) { try MCPTestClient(socket: fixture.socketURL) }
        await fixture.server.stop()  // already stopped: nothing happens

        let again = try await fixture.started()
        #expect(try await again.call("list_devices").text.contains("Fake iPhone"))
        again.close()
        await fixture.server.stop()
    }

    @Test func aSecondServerOnTheSameSocketFails() async throws {
        let fixture = Fixture()
        try await fixture.server.start()
        let rival = TetherAgentServer(
            registry: fixture.registry, approvals: FixedApprovalProvider(.deny), socketURL: fixture.socketURL,
            serverVersion: "rival"
        )
        let error = await #expect(throws: TetherAgentServerError.self) { try await rival.start() }
        #expect(error?.kind == .alreadyRunning)
        #expect(error?.localizedDescription == "Another Tether is already serving agents at \(fixture.socketURL.path(percentEncoded: false)).")
        guard case .failed(let message) = rival.status else {
            Issue.record("rival status is \(rival.status)")
            return
        }
        #expect(message == error?.message)
        // The first server is unharmed.
        let client = try await fixture.connect()
        #expect(try await client.call("list_devices").isError == false)
        client.close()
        await fixture.server.stop()
    }

    @Test func aSocketPathThatIsTooLongFails() async throws {
        let long = URL(filePath: "/tmp/" + String(repeating: "x", count: 120) + "/mcp.sock")
        let server = TetherAgentServer(
            registry: DeviceRegistry(backends: [FakeBackend()]), approvals: FixedApprovalProvider(.deny),
            socketURL: long, serverVersion: "test"
        )
        let error = await #expect(throws: TetherAgentServerError.self) { try await server.start() }
        #expect(error?.kind == .socketPathTooLong)
        #expect(error?.message.contains("Unix sockets allow at most 103") == true)
    }

    @Test func theStateFileFollowsTheServer() async throws {
        let fixture = Fixture()
        // Creating the server says "app running, server off".
        var state = try fixture.state()
        #expect(state["server"] == "off")
        #expect(state["pid"]?.number == Double(getpid()))
        #expect(state["process_started"]?.number != nil)
        let attributes = try FileManager.default.attributesOfItem(atPath: fixture.stateFile.path(percentEncoded: false))
        #expect((attributes[.posixPermissions] as? NSNumber)?.intValue == 0o600)

        try await fixture.server.start()
        state = try fixture.state()
        #expect(state["server"] == "on")

        await fixture.server.stop()
        state = try fixture.state()
        #expect(state["server"] == "off")
    }

    @Test func aHostThatIsGettingReadySaysSoUntilItListens() async throws {
        let fixture = Fixture(options: { $0.startsListening = true })
        var state = try fixture.state()
        #expect(state["server"] == "on")
        #expect(state["starting"] == true)

        try await fixture.server.start()
        state = try fixture.state()
        #expect(state["server"] == "on")
        #expect(state["starting"] == nil)

        // Stopped before it listened: nobody waits for it.
        let stopped = Fixture(options: { $0.startsListening = true })
        await stopped.server.stop()
        #expect(try stopped.state()["server"] == "off")
    }

    @Test func releasingTheServerStopsIt() async throws {
        let folder = URL(filePath: "/tmp/tether-swift-\(UUID().uuidString.prefix(8).lowercased())")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let socket = folder.appending(path: "mcp.sock")
        var server: TetherAgentServer? = TetherAgentServer(
            registry: DeviceRegistry(backends: [FakeBackend()]), approvals: FixedApprovalProvider(.deny),
            socketURL: socket, serverVersion: "test"
        )
        try await server?.start()
        #expect(FileManager.default.fileExists(atPath: socket.path(percentEncoded: false)))
        server = nil
        #expect(await eventually { !FileManager.default.fileExists(atPath: socket.path(percentEncoded: false)) })
    }

    @Test func disconnectAllClosesEveryAgentAndTheServerKeepsListening() async throws {
        // Both agents wait for the person: one on an approval, one on a request for their turn.
        let fixture = Fixture(approvals: [.wait], handoff: [.wait])
        let first = try await fixture.started()
        let second = try await fixture.connect(name: "second-agent")
        #expect(await eventually { fixture.server.status == .running(clientCount: 2) })

        async let approval = first.call("open_url", ["url": "https://example.com"])
        async let handoff = second.call("request_user", ["message": "Sign in with your Apple Account"])
        #expect(await eventually { fixture.approvals.requests.count == 1 && fixture.handoff.requests.count == 1 })

        await fixture.server.disconnectAll()

        // The calls end, the questions are withdrawn, and both connections are closed.
        #expect(await eventually(.seconds(2)) { fixture.approvals.withdrawnCount == 1 })
        #expect(await eventually(.seconds(2)) { fixture.handoff.withdrawnCount == 1 })
        #expect(await eventually { first.isClosed && second.isClosed })
        _ = try? await approval
        _ = try? await handoff
        #expect(await eventually { fixture.server.status == .running(clientCount: 0) })

        // Still listening: an agent connects again and works.
        #expect(FileManager.default.fileExists(atPath: fixture.socketURL.path(percentEncoded: false)))
        let again = try await fixture.connect(name: "returning-agent")
        #expect(try await again.call("list_devices").text.contains("Fake iPhone"))
        again.close()
        await fixture.server.stop()
    }

    @Test func disconnectAllWithNothingRunningDoesNothing() async throws {
        let fixture = Fixture()
        await fixture.server.disconnectAll()
        #expect(fixture.server.status == .stopped)
        try await fixture.server.start()
        await fixture.server.disconnectAll()
        #expect(fixture.server.status == .running(clientCount: 0))
        await fixture.server.stop()
    }
}

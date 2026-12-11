import Foundation
import Testing
import TetherAgent
import TetherAgentTesting
import TetherCore

/// An `AgentAppControl` that records what it was asked and answers as told.
@MainActor
final class RecordingApp: AgentAppControl {
    private(set) var changes: [(String, String)] = []
    private(set) var exports: [URL] = []
    var values = ["appearance": "system", "slim_simulators": "true"]
    var refusal: String?

    func settings() async throws -> [AgentSetting] {
        values.sorted { $0.key < $1.key }.map { AgentSetting(key: $0.key, value: $0.value) }
    }

    func change(_ key: String, to value: String) async throws -> String {
        changes.append((key, value))
        if let refusal { throw AgentAppRefusal(refusal) }
        values[key] = value
        return "Applied \(key)=\(value)."
    }

    func exportDiagnostics(into folder: URL) async throws -> AgentDiagnosticsExport {
        exports.append(folder)
        if let refusal { throw AgentAppRefusal(refusal) }
        return AgentDiagnosticsExport(
            url: folder.appending(path: "Tether Diagnostics.zip"),
            bytes: 2048,
            sections: [
                AgentDiagnosticsSection(title: "App", status: "collected", files: 3),
                AgentDiagnosticsSection(title: "Devices", status: "partly collected", files: 1),
            ]
        )
    }
}

@Suite struct AppToolTests {
    static let tools = ["get_tether_settings", "set_tether_setting", "export_diagnostics"]

    private func names(_ client: MCPTestClient) async throws -> [String] {
        try await client.request("tools/list")["tools"]?.array.compactMap { $0["name"]?.string } ?? []
    }

    @Test func theToolsAreListedOnlyWithAnApp() async throws {
        let plainFixture = Fixture()
        let plain = try await plainFixture.started()
        defer { plain.close() }
        let without = try await names(plain)
        #expect(Self.tools.allSatisfy { !without.contains($0) })

        let app = RecordingApp()
        let fixture = Fixture(options: { $0.app = app })
        let client = try await fixture.started()
        defer { client.close() }
        let with = try await names(client)
        #expect(Self.tools.allSatisfy { with.contains($0) })
    }

    @Test func aHeadlessServerStillOffersThem() async throws {
        let app = RecordingApp()
        let fixture = Fixture(options: {
            $0.app = app
            $0.headless = true
        })
        let client = try await fixture.started()
        defer { client.close() }
        let listed = try await names(client)
        #expect(Self.tools.allSatisfy { listed.contains($0) })
    }

    @Test func readingSettingsNeedsNoApproval() async throws {
        let app = RecordingApp()
        let fixture = Fixture(options: { $0.app = app })
        let client = try await fixture.started()
        defer { client.close() }
        let result = try await client.call("get_tether_settings")
        #expect(!result.isError, "\(result.text)")
        #expect(result.text.contains("\"appearance\""))
        #expect(result.text.contains("only_the_person_changes"))
        #expect(fixture.approvals.requests.isEmpty)
    }

    @Test func aChangeAsksThePersonThenReachesTheApp() async throws {
        let app = RecordingApp()
        let fixture = Fixture(approvals: [.decide(.allowOnce)], options: { $0.app = app })
        let client = try await fixture.started()
        defer { client.close() }
        let result = try await client.call("set_tether_setting", ["key": "appearance", "value": "dark"])
        #expect(!result.isError, "\(result.text)")
        #expect(result.text.contains("Applied appearance=dark."))
        let asked = try #require(fixture.approvals.requests.first)
        #expect(asked.tool == "set_tether_setting")
        #expect(asked.deviceID == nil)
        #expect(asked.detail?.contains("from System to Dark") == true || asked.detail?.contains("system") == true)
        let changes = await app.changes
        #expect(changes.map(\.0) == ["appearance"])
        #expect(changes.map(\.1) == ["dark"])
    }

    @Test func aDeclinedChangeNeverReachesTheApp() async throws {
        let app = RecordingApp()
        let fixture = Fixture(approvals: [.decide(.deny)], options: { $0.app = app })
        let client = try await fixture.started()
        defer { client.close() }
        let result = try await client.call("set_tether_setting", ["key": "slim_simulators", "value": "off"])
        #expect(result.text.hasPrefix("The user declined to "))
        #expect(await app.changes.isEmpty)
    }

    @Test func protectedAndUnknownKeysAreRefusedBeforeAnythingIsAsked() async throws {
        let app = RecordingApp()
        let fixture = Fixture(approvals: [.decide(.allowOnce)], options: { $0.app = app })
        let client = try await fixture.started()
        defer { client.close() }
        let protected = try await client.call("set_tether_setting", ["key": "ask_before_risky_actions", "value": "off"])
        #expect(protected.isError)
        #expect(protected.text.contains("Settings ▸"))
        let unknown = try await client.call("set_tether_setting", ["key": "nonsense", "value": "on"])
        #expect(unknown.isError)
        #expect(unknown.text.contains("appearance"))
        #expect(fixture.approvals.requests.isEmpty)
        #expect(await app.changes.isEmpty)
    }

    @Test func theAppsRefusalIsTheAgentsError() async throws {
        let app = RecordingApp()
        await MainActor.run { app.refusal = "Tether cannot do that now." }
        let fixture = Fixture(approvals: [.decide(.allowOnce)], options: { $0.app = app })
        let client = try await fixture.started()
        defer { client.close() }
        let result = try await client.call("set_tether_setting", ["key": "slim_simulators", "value": "off"])
        #expect(result.isError)
        #expect(result.text.contains("Tether cannot do that now."))
    }

    @Test func aPairedBrowserChangesASettingWithoutBeingAskedButAnAgentIsStillAsked() async throws {
        let app = RecordingApp()
        // Every question would be declined.
        let fixture = Fixture(approvals: [.decide(.deny)], options: { $0.app = app })
        let hostTools = fixture.server.remoteTools().filter { !$0.takesDevice }.map(\.name)
        #expect(hostTools == ["list_simulator_models", "create_simulator", "get_tether_settings", "set_tether_setting"])

        let read = try await fixture.server.callRemoteTool(
            clientID: "browser-1", clientName: "Test Browser", deviceID: "",
            tool: "get_tether_settings", argumentsJSON: "{}", timeout: .seconds(10)
        )
        #expect(!read.isError, "\(read.text)")
        #expect(read.text.contains(#""pane":"Simulators""#), "\(read.text)")
        let changed = try await fixture.server.callRemoteTool(
            clientID: "browser-1", clientName: "Test Browser", deviceID: "",
            tool: "set_tether_setting", argumentsJSON: #"{"key":"appearance","value":"dark"}"#, timeout: .seconds(10)
        )
        #expect(!changed.isError, "\(changed.text)")
        #expect(fixture.approvals.requests.isEmpty)
        #expect(await app.changes.map(\.0) == ["appearance"])

        for arguments in [
            #"{"key":"ask_before_risky_actions","value":false}"#,
            #"{"key":"show_touches","value":false}"#,
            #"{"key":"appearance","value":"light","extra":1}"#,
        ] {
            // Refused before it runs (thrown) or failed by the tool (an error result).
            let refused: Bool
            do {
                refused = try await fixture.server.callRemoteTool(
                    clientID: "browser-1", clientName: "Test Browser", deviceID: "",
                    tool: "set_tether_setting", argumentsJSON: arguments, timeout: .seconds(10)
                ).isError
            } catch {
                refused = true
            }
            #expect(refused, "\(arguments)")
        }
        #expect(await app.changes.count == 1)

        let client = try await fixture.started()
        defer { client.close() }
        let agent = try await client.call("set_tether_setting", ["key": "slim_simulators", "value": "off"])
        #expect(agent.text.hasPrefix("The user declined to "), "\(agent.text)")
        #expect(fixture.approvals.requests.map(\.tool) == ["set_tether_setting"])
        #expect(await app.changes.count == 1)
    }

    @Test func exportingDiagnosticsWritesToTheFolderAndNeedsNoApproval() async throws {
        let app = RecordingApp()
        let downloads = FileManager.default.temporaryDirectory
            .appending(path: "tether-agent-app-\(UUID().uuidString)", directoryHint: .isDirectory)
        defer { try? FileManager.default.removeItem(at: downloads) }
        let fixture = Fixture(options: {
            $0.app = app
            $0.downloadsFolder = downloads
        })
        let client = try await fixture.started()
        defer { client.close() }

        let result = try await client.call("export_diagnostics")
        #expect(!result.isError, "\(result.text)")
        #expect(result.text.contains("Tether Diagnostics.zip"))
        #expect(result.text.contains("Devices (partly collected, 1 files)") || result.text.contains("Devices"))
        let custom = downloads.appending(path: "reports", directoryHint: .isDirectory)
        let second = try await client.call("export_diagnostics", ["folder": .string(custom.path)])
        #expect(!second.isError, "\(second.text)")
        #expect(fixture.approvals.requests.isEmpty)
        let exports = await app.exports.map { $0.standardizedFileURL.path }
        #expect(exports == [downloads.standardizedFileURL.path, custom.standardizedFileURL.path])
    }
}

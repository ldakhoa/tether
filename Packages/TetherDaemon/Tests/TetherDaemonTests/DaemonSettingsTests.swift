import Foundation
import TetherAgent
import TetherCore
import TetherRecording
import Testing
@testable import TetherDaemonCore

/// A scratch `Settings.json` that is removed with the test.
private final class ScratchFile {
    let folder = URL(filePath: NSTemporaryDirectory()).appending(path: "tether-daemon-settings-\(UUID().uuidString)")
    var url: URL { folder.appending(path: "Settings.json") }
    deinit { try? FileManager.default.removeItem(at: folder) }
}

@Test func legacyJevAccessStaysLimitedUntilTheUserChoosesAllApps() throws {
    let file = ScratchFile()
    try FileManager.default.createDirectory(at: file.folder, withIntermediateDirectories: true)
    try Data(#"{"jev_bundle_id":"com.example.Sample"}"#.utf8).write(to: file.url)
    let host = DaemonAppControl(file: file.url)
    #expect(host.jevScope == .app("com.example.Sample"))
    try host.setJevEnabled(true)
    let next = DaemonAppControl(file: file.url)
    #expect(next.jevScope == .allApps)
    try next.setJevEnabled(false)
    #expect(DaemonAppControl(file: file.url).jevScope == .off)
}

@Test func theStandaloneHostOffersOnlyTheSettingsThatChangeWhatItDoes() async throws {
    let file = ScratchFile()
    let control = DaemonAppControl(file: file.url)
    let settings = try await control.settings()
    #expect(settings == [
        AgentSetting(key: "slim_simulators", value: "true"),
        AgentSetting(key: "recording_format", value: "mp4"),
    ])
    #expect(control.slimSimulators)
    #expect(control.recordingFormat == .mp4)
    #expect(!control.exportsDiagnostics)
    #expect(!FileManager.default.fileExists(atPath: file.url.path), "reading writes nothing")
}

@Test func aChangeIsSavedAndReadBackByTheNextHost() async throws {
    let file = ScratchFile()
    let control = DaemonAppControl(file: file.url)
    _ = try await control.change("slim_simulators", to: "false")
    let answer = try await control.change("recording_format", to: "MOV")
    #expect(answer.contains("next recording"))
    #expect(!control.slimSimulators)
    #expect(control.recordingFormat == .mov)

    let stored = try JSONSerialization.jsonObject(with: Data(contentsOf: file.url)) as? [String: Any]
    #expect(stored?["slim_simulators"] as? Bool == false)
    #expect(stored?["recording_format"] as? String == "mov")

    let next = DaemonAppControl(file: file.url)
    #expect(try await next.settings() == [
        AgentSetting(key: "slim_simulators", value: "false"),
        AgentSetting(key: "recording_format", value: "mov"),
    ])
}

@Test func aSettingTheHostDoesNotHaveOrABadValueIsRefusedAndChangesNothing() async throws {
    let file = ScratchFile()
    let control = DaemonAppControl(file: file.url)
    for (key, value) in [
        ("show_touches", "false"), ("appearance", "dark"), ("ask_before_risky_actions", "false"),
        ("slim_simulators", "maybe"), ("recording_format", "avi"),
    ] {
        await #expect(throws: AgentAppRefusal.self, "\(key)=\(value)") {
            _ = try await control.change(key, to: value)
        }
    }
    #expect(control.slimSimulators)
    #expect(control.recordingFormat == .mp4)
    #expect(!FileManager.default.fileExists(atPath: file.url.path))
    await #expect(throws: AgentAppRefusal.self) {
        _ = try await control.exportDiagnostics(into: file.folder)
    }
}

@Test func anUnreadableFileMeansTheDefaultsAndAPartlyKnownOneKeepsWhatItCanRead() async throws {
    let file = ScratchFile()
    try FileManager.default.createDirectory(at: file.folder, withIntermediateDirectories: true)
    try Data("not json".utf8).write(to: file.url)
    #expect(DaemonAppControl(file: file.url).recordingFormat == .mp4)

    try Data(#"{"slim_simulators":false,"recording_format":"avi","later":1}"#.utf8).write(to: file.url)
    let control = DaemonAppControl(file: file.url)
    #expect(!control.slimSimulators)
    #expect(control.recordingFormat == .mp4)
}

@Test func aFailedWriteLeavesTheSettingAsItWas() async throws {
    let file = ScratchFile()
    // A folder where the file should be cannot be replaced by a file.
    try FileManager.default.createDirectory(at: file.url, withIntermediateDirectories: true)
    let control = DaemonAppControl(file: file.url)
    await #expect(throws: AgentAppRefusal.self) {
        _ = try await control.change("recording_format", to: "mov")
    }
    #expect(control.recordingFormat == .mp4)
}

/// Over MCP, a demo daemon lists its two settings with what the browser page reads, asks before an
/// agent's change, keeps the change in its state folder, and refuses the rest.
@Test func aDemoDaemonServesItsSettingsAndKeepsThemInItsStateFolder() async throws {
    let state = URL(filePath: "/tmp/tds-\(UUID().uuidString)")
    defer { try? FileManager.default.removeItem(at: state) }
    let daemon = try TestDaemon(arguments: ["--state-dir", state.path])
    _ = try await daemon.event("started")
    let client = try TestMCP(socket: daemon.socket)
    // A client that says it has a terminal, as the `tether` command does.
    _ = try client.initialize(capabilities: ["experimental": ["tether/terminal": [String: Any]()]])
    let listed = try #require(try client.request("tools/list")["tools"] as? [[String: Any]]).compactMap { $0["name"] as? String }
    #expect(listed.contains("get_tether_settings"))
    #expect(listed.contains("set_tether_setting"))
    #expect(!listed.contains("export_diagnostics"))

    let read = try client.call("get_tether_settings")
    let text = try #require(((read["content"] as? [[String: Any]])?.first?["text"]) as? String)
    let json = try #require(try JSONSerialization.jsonObject(with: Data(text.utf8)) as? [String: Any])
    let entries = try #require(json["settings"] as? [[String: Any]])
    #expect(entries.compactMap { $0["key"] as? String } == ["slim_simulators", "recording_format"])
    #expect(entries[0]["pane"] as? String == "Simulators")
    #expect(entries[0]["value"] as? Bool == true)
    #expect(entries[1]["choices"] as? [String] == ["mp4", "mov"])

    // Detached, with no --allow: an agent's change is put to its own terminal, and a no holds.
    let declined = try client.call(
        "set_tether_setting", arguments: ["key": "recording_format", "value": "mov"], answer: "no")
    #expect(declined["isError"] as? Bool == true)
    let unanswered = try client.call("set_tether_setting", arguments: ["key": "recording_format", "value": "mov"])
    #expect(unanswered["isError"] as? Bool == true)
    let changed = try client.call(
        "set_tether_setting", arguments: ["key": "recording_format", "value": "mov"], answer: "yes")
    #expect(changed["isError"] as? Bool != true, "\(changed)")
    #expect(client.questions.count == 2)
    let refused = try client.call("set_tether_setting", arguments: ["key": "show_touches", "value": false])
    #expect(refused["isError"] as? Bool == true)
    try await daemon.stop()

    let stored = try JSONSerialization.jsonObject(with: Data(contentsOf: state.appending(path: "Settings.json"))) as? [String: Any]
    #expect(stored?["recording_format"] as? String == "mov")
}

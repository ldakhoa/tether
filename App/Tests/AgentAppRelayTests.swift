import Foundation
import Testing
import TetherAgent
import TetherCore
import TetherCoreTesting
import TetherDiagnostics
import TetherRemoteHost
import TetherTheme
@testable import Tether

/// `get_tether_settings`, `set_tether_setting` and `export_diagnostics` through the app's relay.
/// Every setting goes to a defaults suite and a theme store of the test's own, never the app's
/// domain; the suite and its file are removed when the test ends.
@MainActor
struct AgentAppRelayTests {
    /// A suite that is removed when the test ends.
    final class ScratchDefaults {
        let name = "AgentAppRelayTests-\(UUID().uuidString)"
        let defaults: UserDefaults

        init() {
            defaults = UserDefaults(suiteName: name)!
            defaults.removePersistentDomain(forName: name)
        }

        /// What the test wrote to the suite itself, apart from defaults registered for the process.
        var written: [String: Any] { defaults.persistentDomain(forName: name) ?? [:] }

        deinit {
            defaults.removePersistentDomain(forName: name)
            // The empty domain still leaves its file behind.
            try? FileManager.default.removeItem(at: URL.libraryDirectory.appending(path: "Preferences/\(name).plist"))
        }
    }

    struct Setup {
        let scratch: ScratchDefaults
        let relay: AgentAppRelay
        let model: AppModel
        let themes: ThemeStore
        var defaults: UserDefaults { scratch.defaults }
    }

    private func setup(
        headless: Bool = false,
        makeExport: (@MainActor (AppModel) -> DiagnosticsExportModel)? = nil
    ) -> Setup {
        let scratch = ScratchDefaults()
        let relay = AgentAppRelay(defaults: scratch.defaults, headless: headless, makeExport: makeExport)
        let themes = ThemeStore(storage: InMemoryThemeStorage())
        relay.themes = themes
        let model = AppModel(environment: AppEnvironment(
            registry: DeviceRegistry(backends: [FakeBackend()]),
            agentServer: FakeAgentServer(),
            approvals: ApprovalCenter(),
            appControl: relay
        ))
        return Setup(scratch: scratch, relay: relay, model: model, themes: themes)
    }

    private func read(_ relay: AgentAppRelay) async throws -> [String: String] {
        Dictionary(uniqueKeysWithValues: try await relay.settings().map { ($0.key, $0.value) })
    }

    // MARK: Reading

    @Test func theModelConnectsTheRelay() async {
        let setup = setup()
        #expect(setup.relay.model === setup.model)
        let orphan = AgentAppRelay(defaults: ScratchDefaults().defaults, headless: false)
        await #expect(throws: AgentAppRefusal.self) { try await orphan.change("show_touches", to: "false") }
        await #expect(throws: AgentAppRefusal.self) { try await orphan.exportDiagnostics(into: FileManager.default.temporaryDirectory) }
    }

    @Test func everySettableKeyIsReadWithItsDefault() async throws {
        let setup = setup()
        let values = try await read(setup.relay)
        #expect(Set(values.keys) == Set(AgentAppRelay.Key.allCases.map(\.rawValue)))
        #expect(values["appearance"] == "system")
        #expect(values["play_sound_for_requests"] == "true")
        #expect(values["slim_simulators"] == "true")
        #expect(values["show_in_menu_bar"] == "false")
        #expect(values["show_device_frame"] == "true")
        #expect(values["show_touches"] == "true")
        #expect(values["copy_screenshots_to_clipboard"] == "true")
        #expect(values["screenshots_include_frame"] == "false")
        #expect(values["recording_format"] == "mp4")
        #expect(values["recordings_include_frame"] == "false")
    }

    // MARK: Changing

    @Test func eachSwitchReachesTheDefaultsTheSettingsPaneIsBoundTo() async throws {
        let setup = setup()
        let switches: [(String, String, Bool)] = [
            ("play_sound_for_requests", Preferences.playSoundForRequests, false),
            ("slim_simulators", Preferences.startSimulatorsSlim, false),
            ("show_device_frame", Preferences.showDeviceFrame, false),
            ("show_touches", Preferences.showTouches, false),
            ("copy_screenshots_to_clipboard", Preferences.copyScreenshotsToClipboard, false),
            ("screenshots_include_frame", Preferences.screenshotsIncludeFrame, true),
            ("recordings_include_frame", Preferences.recordingsIncludeFrame, true),
        ]
        for (key, defaultsKey, target) in switches {
            let said = try await setup.relay.change(key, to: String(target))
            #expect(said.contains("applied"), "\(key)")
            #expect(setup.defaults.object(forKey: defaultsKey) as? Bool == target, "\(key)")
            #expect(try await read(setup.relay)[key] == String(target), "\(key)")
        }
        // The models Settings feeds read the same keys.
        #expect(!Preferences.playsSoundForRequests(in: setup.defaults))
        #expect(FramedCaptureSettings.screenshotsIncludeFrame(in: setup.defaults))
        // And a switch can be turned back.
        _ = try await setup.relay.change("show_touches", to: "TRUE")
        #expect(setup.defaults.bool(forKey: Preferences.showTouches))
    }

    @Test func theRecordingFormatReachesTheRecordingSetting() async throws {
        let setup = setup()
        _ = try await setup.relay.change("recording_format", to: "mov")
        #expect(Preferences.recordingFormat(in: setup.defaults) == .mov)
        #expect(try await read(setup.relay)["recording_format"] == "mov")
        await #expect(throws: AgentAppRefusal.self) { try await setup.relay.change("recording_format", to: "avi") }
        #expect(Preferences.recordingFormat(in: setup.defaults) == .mov)
    }

    @Test func theAppearanceReachesTheThemeStore() async throws {
        let setup = setup()
        _ = try await setup.relay.change("appearance", to: "dark")
        #expect(setup.themes.appearance == .dark)
        #expect(setup.themes.forcedScheme == .dark)
        #expect(try await read(setup.relay)["appearance"] == "dark")
        _ = try await setup.relay.change("appearance", to: "system")
        #expect(setup.themes.forcedScheme == nil)
        await #expect(throws: AgentAppRefusal.self) { try await setup.relay.change("appearance", to: "sepia") }
        #expect(setup.themes.appearance == .system)

        // Without the store (the app is still starting) nothing is changed.
        setup.relay.themes = nil
        await #expect(throws: AgentAppRefusal.self) { try await setup.relay.change("appearance", to: "dark") }
    }

    @Test func theMenuBarItemFollowsTheModel() async throws {
        let setup = setup()
        _ = try await setup.relay.change("show_in_menu_bar", to: "true")
        #expect(setup.model.menuBar.isShown)
        #expect(try await read(setup.relay)["show_in_menu_bar"] == "true")
        _ = try await setup.relay.change("show_in_menu_bar", to: "false")
        #expect(!setup.model.menuBar.isShown)
    }

    @Test func headlessThereIsNoMenuBarItemToChange() async {
        let setup = setup(headless: true)
        await #expect(throws: AgentAppRefusal.self) { try await setup.relay.change("show_in_menu_bar", to: "true") }
        #expect(!setup.model.menuBar.isShown)
    }

    @Test func aValueTheSettingDoesNotTakeIsRefused() async {
        let setup = setup()
        await #expect(throws: AgentAppRefusal.self) { try await setup.relay.change("show_touches", to: "maybe") }
        // Nothing was written to the suite (registered defaults are process-wide, so look at its own domain).
        #expect(setup.scratch.written.isEmpty)
    }

    // MARK: Refused

    /// What only the person changes: the core refuses these before asking, and the relay refuses
    /// them again if one ever arrives, leaving every store as it was.
    @Test func everyKeyOnlyThePersonChangesIsRefusedAndNothingChanges() async throws {
        let setup = setup()
        let refused = [
            "mcp_server", "ask_before_risky_actions", "always_allowed_actions", "automation_mode",
            "saved_passcodes", "remote_control", "paired_devices", "open_at_login", "command_line_tool",
            "agent_skill", "check_for_updates_automatically", "download_updates_automatically",
            "stop_simulators_on_quit", "lookin_tools", "alert_when_device_needs_me", "screenshot_folder",
            "recording_folder", "not_a_setting",
        ]
        for key in refused {
            await #expect(throws: AgentAppRefusal.self, "\(key)") { try await setup.relay.change(key, to: "true") }
        }
        #expect(setup.scratch.written.isEmpty)
        #expect(setup.themes.appearance == .system)
        // None of them is among the settings the relay reads.
        let known = try await read(setup.relay).keys
        #expect(refused.allSatisfy { !known.contains($0) })
    }

    // MARK: Diagnostics

    @Test func theExportWritesTheScrubbedZipToTheFolderWithNoWindow() async throws {
        let folder = FileManager.default.temporaryDirectory
            .appending(path: "AgentAppRelayTests-\(UUID().uuidString)", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let setup = setup(makeExport: { _ in
            DiagnosticsExportModel(sources: [PlantedSource()]) {
                DiagnosticsSetup.configuration(
                    info: ["CFBundleShortVersionString": "0.1.0", "CFBundleVersion": "7"],
                    settings: [:],
                    deviceNames: ["Planted Device"],
                    socketPath: nil,
                    identity: HostIdentity(homePath: "/Users/tester-home", userName: "tester", fullName: "Test Person", computerName: "Planted Mac"),
                    macNames: ["Planted Mac"]
                )
            }
        })

        let written = try await setup.relay.exportDiagnostics(into: folder)
        #expect(written.url.deletingLastPathComponent().standardizedFileURL == folder.standardizedFileURL)
        #expect(written.url.pathExtension == "zip")
        #expect(written.bytes > 0)
        #expect(written.sections.map(\.title) == ["Planted"])
        #expect(written.sections.first?.status == "collected")
        #expect(written.sections.first?.files == 1)
        // The agent never gets a sheet.
        #expect(setup.model.diagnosticsExport == nil)

        // The planted names are not in the archive's text.
        let unzipped = folder.appending(path: "unzipped", directoryHint: .isDirectory)
        let ditto = Process()
        ditto.executableURL = URL(filePath: "/usr/bin/ditto")
        ditto.arguments = ["-x", "-k", written.url.path(percentEncoded: false), unzipped.path(percentEncoded: false)]
        try ditto.run()
        ditto.waitUntilExit()
        #expect(ditto.terminationStatus == 0)
        for path in try FileManager.default.subpathsOfDirectory(atPath: unzipped.path(percentEncoded: false)) {
            let url = unzipped.appending(path: path)
            guard let text = try? String(contentsOf: url, encoding: .utf8) else { continue }
            for forbidden in ["Planted Device", "Planted Mac", "/Users/tester-home"] {
                #expect(!text.contains(forbidden), "\(forbidden) is in \(path)")
            }
        }
    }

    @Test func statusWordsMatchTheSheet() {
        #expect(AgentAppRelay.statusWord(.ok) == "collected")
        #expect(AgentAppRelay.statusWord(.problems) == "partly collected")
        #expect(AgentAppRelay.statusWord(.failed) == "failed")
        #expect(AgentAppRelay.statusWord(.skipped) == "not collected")
    }
}

/// One file that names a device and the Mac the way real logs do.
private struct PlantedSource: DiagnosticSource {
    let id = "planted"
    let title = "Planted"
    let summary = "Lines that name a device and the Mac, for the test."
    let primaryFile = "planted.txt"

    func collect(_ context: SourceContext) async throws -> SourceOutput {
        SourceOutput(files: [
            SourceFile(
                name: "planted.txt",
                text: "Mirror started for Planted Device\nBonjour: Planted Mac\nSocket at /Users/tester-home/mcp.sock\n",
                about: "Planted lines."
            ),
        ])
    }
}

/// `start_browser_pairing` through the app's relay, over the fake remote control.
@MainActor
struct AgentBrowserRelayTests {
    @Test func pairingReachesTheRemoteModelAndComesBackForTheAgent() async throws {
        let relay = AgentAppRelay(defaults: UserDefaults(suiteName: "AgentBrowserRelayTests-\(UUID().uuidString)")!, headless: true)
        let model = AppModel(environment: AppEnvironment(
            registry: DeviceRegistry(backends: [FakeBackend()]),
            agentServer: FakeAgentServer(),
            approvals: ApprovalCenter(),
            remoteControl: FakeRemoteControl(),
            appControl: relay
        ))
        relay.model = model
        let pairing = try await relay.startBrowserPairing(AgentBrowserPairingRequest(network: true, allowHosts: ["mac.example.ts.net"]))
        #expect(pairing.code == FakeRemoteControl.demoCode)
        #expect(pairing.localLink.absoluteString.hasSuffix("#pair=\(FakeRemoteControl.demoCode)"))
        #expect(pairing.port == Tether.identity.remoteBrowserPort)
        #expect(pairing.networkLinks.count == FakeRemoteControl.networkAccess.pageURLs.count)
        #expect(pairing.certificateFingerprint == FakeRemoteControl.networkAccess.certificateFingerprint)
        #expect(pairing.allowedHosts == ["mac.example.ts.net"])
        #expect(pairing.turnedOnRemote)
        #expect(model.remote.isOnForThisRun)
    }

    @Test func beforeTheModelExistsItRefuses() async {
        let relay = AgentAppRelay(defaults: UserDefaults(suiteName: "AgentBrowserRelayTests-\(UUID().uuidString)")!, headless: true)
        do {
            _ = try await relay.startBrowserPairing(AgentBrowserPairingRequest())
            Issue.record("expected a refusal")
        } catch {
            #expect(error.localizedDescription == "Tether is still starting; try again in a moment.")
        }
    }

    @Test func aCodeTheHubOpenedForAMemberIsNeitherHandedOutNorReplaced() async {
        let relay = AgentAppRelay(defaults: UserDefaults(suiteName: "AgentBrowserRelayTests-\(UUID().uuidString)")!, headless: true)
        let fake = FakeRemoteControl()
        let model = AppModel(environment: AppEnvironment(
            registry: DeviceRegistry(backends: [FakeBackend()]),
            agentServer: FakeAgentServer(),
            approvals: ApprovalCenter(),
            remoteControl: fake,
            appControl: relay
        ))
        relay.model = model
        fake.openMemberPairing(code: "517204")
        do {
            _ = try await relay.startBrowserPairing(AgentBrowserPairingRequest())
            Issue.record("expected a refusal")
        } catch {
            #expect(error.localizedDescription == RemoteModel.memberIsPairing)
        }
        guard case .open("517204", _, _, _) = fake.pairingState else {
            Issue.record("the member's code was replaced: \(fake.pairingState)")
            return
        }
        #expect(fake.pairingsOpened == 0)
    }

    @Test func theActionHasANameInSafety() {
        #expect(ApprovalPolicy.actionName(for: "start_browser_pairing") == "Open browser pairing")
    }
}

import Foundation
import Testing
import TetherCore
import TetherCoreTesting
import TetherDiagnostics
@testable import Tether

/// Help ▸ Export Diagnostics…: the configuration the app builds, and that no device name or Mac
/// name survives into the zip.
@MainActor
struct DiagnosticsExportTests {
    nonisolated static let deviceName = "Test Person's iPhone"
    nonisolated static let macName = "Test Person's Mac Studio"

    /// A registry like the app's, with a real-looking device next to the fakes.
    private func registry() -> DeviceRegistry {
        let devices = FakeBackend.sampleDevices() + [
            DeviceDescriptor(
                id: "00008110-0011223344556677", name: Self.deviceName, kind: .physical, platform: .iOS,
                osVersion: "26.2", modelName: "iPhone 17 Pro", state: .booted, backendID: "fake"
            ),
        ]
        return DeviceRegistry(backends: [FakeBackend(devices: devices)])
    }

    private var identity: HostIdentity {
        HostIdentity(homePath: "/Users/tester-home", userName: "tester", fullName: "Test Person", computerName: Self.macName)
    }

    private func configuration(names: [String]) -> DiagnosticsConfiguration {
        DiagnosticsSetup.configuration(
            info: ["CFBundleShortVersionString": "0.1.0", "CFBundleVersion": "7", "CFBundleIdentifier": "dev.tether.Tether"],
            settings: ["Selection": Self.deviceName, "ShowDeviceFrame": true],
            deviceNames: names,
            socketPath: "/Users/tester-home/Library/Application Support/Tether/mcp.sock",
            identity: identity,
            macNames: ["Test Person’s Mac Studio"]
        )
    }

    @Test func configurationCarriesEveryDeviceNameInRedactions() async {
        let names = await registry().refresh().map(\.name)
        let configuration = configuration(names: names)
        #expect(configuration.extraRedactions.contains(Self.deviceName))
        #expect(configuration.extraRedactions.contains("Fake iPhone"))
        #expect(configuration.extraRedactions.contains(Self.macName))
        #expect(configuration.extraRedactions.contains("Test Person’s Mac Studio"))
        #expect(configuration.appVersion == "0.1.0")
        #expect(configuration.appBuild == "7")
        #expect(configuration.settings["ShowDeviceFrame"] == "true")
        #expect(configuration.socketPath.hasSuffix("Tether/mcp.sock"))
        #expect(configuration.agents.map(\.name) == AgentClientsModel.connectableClients.map(\.displayName))
        #expect(configuration.agents.allSatisfy { $0.marker == Tether.mcpExecutableName })
    }

    @Test func redactionsAreUniqueAndNeverBlank() {
        #expect(DiagnosticsSetup.redactions(deviceNames: ["A", " A ", "", "B"], macNames: ["B", "Mac"]) == ["A", "B", "Mac"])
    }

    @Test func defaultFileNameHasTheDate() {
        let date = Date(timeIntervalSince1970: 1_764_806_400)  // 2025-12-04 UTC
        let name = DiagnosticsSetup.defaultFileName(for: date)
        #expect(name.hasPrefix("Tether Diagnostics 2025-12-0"))
        #expect(name.hasSuffix(".zip"))
    }

    /// The whole path the sheet takes: collect, then save the same collection, then unzip it and
    /// look for the names in every file. Set `TETHER_DIAGNOSTICS_OUTPUT` (through xcodebuild,
    /// `TEST_RUNNER_TETHER_DIAGNOSTICS_OUTPUT`) to keep the zip in a folder of your choice.
    @Test func exportedZipHoldsNoDeviceOrMacName() async throws {
        let names = await registry().refresh().map(\.name)
        let configuration = configuration(names: names)
        let export = DiagnosticsExportModel(sources: [PlantedSource(), SettingsSource()]) { configuration }
        await export.collect()
        let report = try #require(export.report)
        #expect(report.sections.map(\.id) == ["planted", "settings"])

        let kept = ProcessInfo.processInfo.environment["TETHER_DIAGNOSTICS_OUTPUT"].flatMap { $0.isEmpty ? nil : $0 }
        let folder = kept.map { URL(filePath: $0, directoryHint: .isDirectory) }
            ?? FileManager.default.temporaryDirectory.appending(path: "DiagnosticsExportTests-\(UUID().uuidString)")
        defer {
            if kept == nil { try? FileManager.default.removeItem(at: folder) }
        }
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let saved = try #require(await export.save(to: folder.appending(path: DiagnosticsSetup.defaultFileName(for: Date()))))
        #expect(export.errorMessage == nil)

        let unzipped = folder.appending(path: "unzipped", directoryHint: .isDirectory)
        try? FileManager.default.removeItem(at: unzipped)
        let ditto = Process()
        ditto.executableURL = URL(filePath: "/usr/bin/ditto")
        ditto.arguments = ["-x", "-k", saved.path(percentEncoded: false), unzipped.path(percentEncoded: false)]
        try ditto.run()
        ditto.waitUntilExit()
        #expect(ditto.terminationStatus == 0)

        let files = try FileManager.default.subpathsOfDirectory(atPath: unzipped.path(percentEncoded: false))
        var checked = 0
        for path in files {
            let url = unzipped.appending(path: path)
            var isFolder: ObjCBool = false
            guard FileManager.default.fileExists(atPath: url.path(percentEncoded: false), isDirectory: &isFolder),
                  !isFolder.boolValue else { continue }
            let text = try String(contentsOf: url, encoding: .utf8)
            for forbidden in [Self.deviceName, Self.macName, "Test Person’s Mac Studio", "Fake iPhone", "/Users/tester-home"] {
                #expect(!text.contains(forbidden), "\(forbidden) is in \(path)")
                #expect(!path.contains(forbidden))
            }
            checked += 1
        }
        // README, summary.json, the planted log and settings.
        #expect(checked >= 4)
    }
}

/// Text in which the names turn up the way they do in real logs and command output.
private struct PlantedSource: DiagnosticSource {
    let id = "planted"
    let title = "Planted"
    let summary = "Lines that name the devices and the Mac, for the test."
    let primaryFile = "planted.txt"

    func collect(_ context: SourceContext) async throws -> SourceOutput {
        SourceOutput(files: [
            SourceFile(
                name: "planted.txt",
                text: """
                    Mirror started for \(DiagnosticsExportTests.deviceName) (USB)
                    Fake iPhone booted
                    Bonjour: \(DiagnosticsExportTests.macName) is listening
                    Socket at /Users/tester-home/Library/Application Support/Tether/mcp.sock
                    """,
                about: "Planted lines."
            ),
        ])
    }
}

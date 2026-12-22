import Foundation
import Testing
import TetherAgent
import TetherCore
import TetherDiagnostics
import TetherPhysical
@testable import Tether

/// The test host is the Debug app: it must be a different app from the release to macOS and keep
/// everything in its own places, while the release's values stay as they were.
struct DebugBuildTests {
    private let support = URL(filePath: "/Users/a/Library/Application Support", directoryHint: .isDirectory)

    @Test func theTestHostIsTheDebugApp() {
        #expect(Bundle.main.bundleIdentifier == "dev.tether.Tether.debug")
        #expect(Bundle.main.object(forInfoDictionaryKey: "CFBundleDisplayName") as? String == "Tether Debug")
        #expect(Tether.identity.displayName == "Tether Debug")
        #expect(Tether.identity.mcpSocketURL().path(percentEncoded: false).hasSuffix("/Library/Application Support/Tether Debug/mcp.sock"))
        #expect(KeychainPasscodeStore.appService == "dev.tether.Tether.debug.device-passcodes")
        #expect(HeadlessOptions.logPath == "Library/Logs/Tether Debug/Headless.log")
    }

    @Test func defaultReviewsStayWithTheRunningBuild() {
        // Only compare paths. No review needs to be read or written.
        let folder = LiveReviewService().reviewsFolder
        #expect(folder.standardizedFileURL == Tether.identity.reviewsDirectory().standardizedFileURL)
        #expect(folder.standardizedFileURL != TetherIdentity.release.reviewsDirectory().standardizedFileURL)
        #expect(LiveReviewService.defaultFolder(for: Tether.identity, support: support)
            == Tether.identity.reviewsDirectory(base: support))
    }

    @Test func aDebugBuildNeverUpdates() {
        // Even with a complete configuration, a debug build makes no Sparkle updater.
        let complete = UpdateConfiguration(feedURL: URL(string: "https://example.com/appcast.xml"), publicKey: "key")
        #expect(UpdateAvailability.isDebugBuild)
        #expect(UpdateAvailability.decide(configuration: complete, options: LaunchOptions(arguments: [], environment: [:]), startsHidden: false) == .development)
    }

    @Test func theDriverProjectCopyFollowsTheBuild() {
        #expect(DriverProjectCopy.destination(for: .release, support: support).path(percentEncoded: false)
            == "/Users/a/Library/Application Support/dev.tether.Tether/DriverProject/")
        #expect(DriverProjectCopy.destination(for: Tether.identity, support: support).path(percentEncoded: false)
            == "/Users/a/Library/Application Support/dev.tether.Tether.debug/DriverProject/")
    }

    @Test func diagnosticsReadTheExportingBuild() {
        let person = HostIdentity(homePath: "/Users/tester-home", userName: "tester", fullName: "Test Person", computerName: "Planted Mac")
        let release = DiagnosticsSetup.configuration(
            info: ["CFBundleIdentifier": "dev.tether.Tether"], settings: [:], deviceNames: [], socketPath: nil,
            identity: person, macNames: []
        )
        #expect(release.applicationSupportPath == "/Users/tester-home/Library/Application Support/Tether")
        #expect(release.subsystemPrefix == "dev.tether")
        #expect(release.appName == "Tether")

        let debug = DiagnosticsSetup.configuration(
            info: ["CFBundleIdentifier": "dev.tether.Tether.debug"], settings: [:], deviceNames: [], socketPath: nil,
            identity: person, macNames: []
        )
        #expect(debug.applicationSupportPath == "/Users/tester-home/Library/Application Support/Tether Debug")
        #expect(debug.subsystemPrefix == "dev.tether.Tether.debug")
        #expect(debug.appName == "Tether Debug")
        #expect(debug.bundleIdentifier == "dev.tether.Tether.debug")
        if ProcessInfo.processInfo.environment[Tether.mcpSocketEnvironmentKey] == nil {
            #expect(release.socketPath == "/Users/tester-home/Library/Application Support/Tether/mcp.sock")
            #expect(debug.socketPath == "/Users/tester-home/Library/Application Support/Tether Debug/mcp.sock")
        }
    }
}

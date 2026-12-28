import Foundation
import Testing
@testable import TetherCore

/// The release's names and folders never change: the person's Tether, its settings and its
/// Keychain items depend on them. A Debug build gets its own.
struct TetherIdentityTests {
    private let support = URL(filePath: "/Users/a/Library/Application Support", directoryHint: .isDirectory)
    private let caches = URL(filePath: "/Users/a/Library/Caches", directoryHint: .isDirectory)

    @Test func theReleaseValuesAreFixed() {
        let release = TetherIdentity.release
        #expect(release.bundleIdentifier == "dev.tether.Tether")
        #expect(release.isRelease)
        #expect(release.variant == nil)
        #expect(release.displayName == "Tether")
        #expect(release.applicationSupportDirectory(base: support).path(percentEncoded: false) == "/Users/a/Library/Application Support/Tether/")
        #expect(release.mcpSocketURL(base: support).path(percentEncoded: false) == "/Users/a/Library/Application Support/Tether/mcp.sock")
        #expect(release.bundleSupportDirectory(base: support).path(percentEncoded: false) == "/Users/a/Library/Application Support/dev.tether.Tether/")
        #expect(release.cachesDirectory(base: caches).path(percentEncoded: false) == "/Users/a/Library/Caches/dev.tether.Tether/")
        #expect(release.headlessLogPath == "Library/Logs/Tether/Headless.log")
        #expect(release.loggerSubsystem == "dev.tether.Tether")
        // As `tether app quit` posts it (`QUIT_REQUEST` in the command).
        #expect(release.quitRequestName == "dev.tether.Tether.quitRequest")
        #expect(release.passcodeKeychainService == "dev.tether.Tether.device-passcodes")
        #expect(release.remoteKeychainService == "dev.tether.Tether.remote")
        #expect(release.remoteCredentialsDirectory(base: support).path(percentEncoded: false)
            == "/Users/a/Library/Application Support/Tether/Remote Control/")
        #expect(release.remoteBrowserPort == 48631)
        #expect(release.remoteBrowserSecurePort == 48633)
        #expect(release.remoteCompanionPort == 48637)
    }

    @Test func aDebugBuildHasItsOwn() {
        let debug = TetherIdentity.resolving("dev.tether.Tether.debug")
        #expect(debug.variant == "debug")
        #expect(!debug.isRelease)
        #expect(debug.displayName == "Tether Debug")
        let socket = debug.mcpSocketURL(base: support).path(percentEncoded: false)
        #expect(socket == "/Users/a/Library/Application Support/Tether Debug/mcp.sock")
        // A long home folder still fits a Unix socket path (103 bytes).
        let longHome = URL(filePath: "/Users/" + String(repeating: "x", count: 32) + "/Library/Application Support", directoryHint: .isDirectory)
        #expect(debug.mcpSocketURL(base: longHome).path(percentEncoded: false).utf8.count < 104)
        #expect(debug.bundleSupportDirectory(base: support).path(percentEncoded: false) == "/Users/a/Library/Application Support/dev.tether.Tether.debug/")
        #expect(debug.cachesDirectory(base: caches).path(percentEncoded: false) == "/Users/a/Library/Caches/dev.tether.Tether.debug/")
        #expect(debug.headlessLogPath == "Library/Logs/Tether Debug/Headless.log")
        #expect(debug.loggerSubsystem == "dev.tether.Tether.debug")
        #expect(debug.quitRequestName == "dev.tether.Tether.debug.quitRequest")
        #expect(debug.passcodeKeychainService == "dev.tether.Tether.debug.device-passcodes")
        #expect(debug.remoteKeychainService == "dev.tether.Tether.debug.remote")
        #expect(debug.remoteCredentialsDirectory(base: support).path(percentEncoded: false)
            == "/Users/a/Library/Application Support/Tether Debug/Remote Control/")
        #expect(debug.remoteBrowserPort == 48632)
        #expect(debug.remoteBrowserPort != TetherIdentity.release.remoteBrowserPort)
        #expect(debug.remoteBrowserSecurePort == 48634)
        #expect(debug.remoteCompanionPort == 48638)
        #expect(Set(debug.remotePorts + TetherIdentity.release.remotePorts).count == 6)
    }

    @Test func nightlyRunsBesideStableAndDebug() {
        let nightly = TetherIdentity.resolving("dev.tether.Tether.nightly")
        let debug = TetherIdentity.resolving("dev.tether.Tether.debug")
        #expect(nightly.displayName == "Tether Nightly")
        #expect(nightly.commandName == "tether-nightly")
        #expect(TetherIdentity.release.commandName == "tether")
        #expect(nightly.mcpSocketURL(base: support).path(percentEncoded: false) == "/Users/a/Library/Application Support/Tether Nightly/mcp.sock")
        let builds = [TetherIdentity.release, debug, nightly]
        #expect(Set(builds.flatMap(\.remotePorts)).count == 9)
        for other in [TetherIdentity.release, debug] {
            #expect(nightly.quitRequestName != other.quitRequestName)
            #expect(nightly.passcodeKeychainService != other.passcodeKeychainService)
            #expect(nightly.remoteKeychainService != other.remoteKeychainService)
            #expect(nightly.cachesDirectory(base: caches) != other.cachesDirectory(base: caches))
            #expect(nightly.bundleSupportDirectory(base: support) != other.bundleSupportDirectory(base: support))
        }
    }

    @Test func otherBundlesAreTheRelease() {
        for other in [nil, "com.apple.dt.xctest.tool", "dev.tether.TetherTests", "dev.tether.Tether."] as [String?] {
            #expect(TetherIdentity.resolving(other) == .release)
        }
        #expect(TetherIdentity.resolving("dev.tether.Tether") == .release)
    }

    /// A package test runs outside any Tether bundle, so the running values are the release's.
    @Test func outsideTetherTheRunningValuesAreTheRelease() {
        #expect(Tether.identity == .release)
        #expect(KeychainPasscodeStore.appService == "dev.tether.Tether.device-passcodes")
        #expect(TemporarySimulatorRecord.defaultFileURL.path(percentEncoded: false).hasSuffix("/Library/Application Support/Tether/TemporarySimulators.json"))
    }
}

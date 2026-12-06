import Foundation
import Testing
import TetherCore
import TetherRemoteHost
@testable import Tether

/// Where each kind of launch keeps the remote control keys and the saved passcodes. Nothing here
/// reads or writes the Keychain or a file: the stores are only made, never used.
@MainActor
struct SecretStorageTests {
    private let team = CodeSigningKind.stable(teamIdentifier: "ABCDE12345")
    private let support = URL(filePath: "/Users/someone/Library/Application Support", directoryHint: .isDirectory)
    private let debug = TetherIdentity.resolving("dev.tether.Tether.debug")

    private func options(_ arguments: [String] = [], environment: [String: String] = [:]) -> LaunchOptions {
        LaunchOptions(arguments: ["Tether"] + arguments, environment: environment)
    }

    // MARK: Which storage

    @Test func theDemoAndTheTestHostKeepEverythingInMemory() {
        let launches = [
            options(["--demo"]),
            options(environment: ["TETHER_DEMO": "1"]),
            options(environment: ["XCTestSessionIdentifier": "1"]),
            options(environment: ["XCTestConfigurationFilePath": "/tmp/x.xctestconfiguration"]),
            // A demo started by an agent, or headless, is still the demo.
            options(["--demo", Tether.launchedByAgentArgument]),
            options(["--demo", HeadlessOptions.argument]),
        ]
        for launch in launches {
            #expect(SecretStorage.choose(for: launch, signature: team) == .memory)
            #expect(SecretStorage.choose(for: launch, signature: .unstable) == .memory)
        }
    }

    @Test func aBuildSignedWithATeamUsesTheKeychain() {
        for launch in [options(), options([Tether.launchedByAgentArgument]), options([HeadlessOptions.argument])] {
            #expect(SecretStorage.choose(for: launch, signature: team) == .keychain)
        }
    }

    /// A normal launch, an agent's hidden launch and a headless one alike: a build signed ad hoc
    /// never reaches for the Keychain, so it never asks for the login password.
    @Test func aBuildSignedAdHocNeverUsesTheKeychain() {
        for launch in [options(), options([Tether.launchedByAgentArgument]), options([HeadlessOptions.argument])] {
            #expect(SecretStorage.choose(for: launch, signature: .unstable) == .adHocBuild)
        }
    }

    // MARK: Which stores

    @Test func inMemoryStoresForTheDemo() {
        #expect(SecretStorage.memory.passcodeStore(identity: debug) is InMemoryPasscodeStore)
        #expect(SecretStorage.memory.remoteStore(identity: debug, base: support) is MemorySecureStore)
        #expect(!SecretStorage.memory.keepsPasscodesUntilQuit)
    }

    @Test func theKeychainStoresUseTheBuildsOwnServices() throws {
        let passcodes = try #require(SecretStorage.keychain.passcodeStore(identity: debug) as? KeychainPasscodeStore)
        #expect(passcodes.service == "dev.tether.Tether.debug.device-passcodes")
        let remote = try #require(SecretStorage.keychain.remoteStore(identity: .release, base: support) as? KeychainSecureStore)
        #expect(remote.service == "dev.tether.Tether.remote")
        #expect(!SecretStorage.keychain.keepsPasscodesUntilQuit)
    }

    /// Pairings go in the build's own Application Support folder; passcodes are not written
    /// anywhere.
    @Test func aBuildSignedAdHocKeepsPairingsInItsFolderAndPasscodesInMemory() throws {
        #expect(SecretStorage.adHocBuild.passcodeStore(identity: debug) is InMemoryPasscodeStore)
        let remote = try #require(SecretStorage.adHocBuild.remoteStore(identity: debug, base: support) as? FileSecureStore)
        #expect(remote.directory.path(percentEncoded: false) == "/Users/someone/Library/Application Support/Tether Debug/Remote Control/")
        #expect(SecretStorage.adHocBuild.keepsPasscodesUntilQuit)
    }

    // MARK: The app as it runs

    @Test func theTestHostNeverTouchesRealSecrets() throws {
        // Whatever the signature says, the test host gets the demo's fakes.
        let environment = AppEnvironment.make(
            for: options(environment: ["XCTestSessionIdentifier": "1"]), signature: FixedCodeSignatureReader(team)
        )
        #expect(environment.secretStorage == .memory)
        #expect(environment.remoteControl is FakeRemoteControl)
        #expect(environment.automation.store is InMemoryPasscodeStore)
        #expect(LaunchOptions.current.usesDemo)
    }

    /// The test host is the Debug app, built here ad hoc: a live launch of the same build would
    /// keep its secrets away from the Keychain.
    @Test func thisBuildIsSignedAdHoc() {
        let signature = SecurityCodeSignatureReader().runningSigningKind()
        #expect(signature == .unstable)
        #expect(SecretStorage.choose(for: options(), signature: signature) == .adHocBuild)
    }

    // MARK: What Settings says

    @Test func settingsSaysWherePasscodesAreKept() {
        let center = HandoffCenter()
        let automation = DeviceAutomation(store: InMemoryPasscodeStore(), person: center, unlockers: { _ in nil })
        let keychain = AutomationSettings(automation: automation, handoffs: center, store: nil)
        #expect(keychain.savedPasscodesItem.detail.contains("Keychain"))
        #expect(keychain.whereSaved.contains("Keychain"))
        let adHoc = AutomationSettings(automation: automation, handoffs: center, store: nil, keepsPasscodesUntilQuit: true)
        #expect(!adHoc.savedPasscodesItem.detail.contains("Keychain"))
        #expect(adHoc.savedPasscodesItem.detail.contains("until it quits"))
        #expect(adHoc.whereSaved.contains("until Tether quits"))
        #expect(adHoc.savedPasscodesItem.title == keychain.savedPasscodesItem.title)
    }
}

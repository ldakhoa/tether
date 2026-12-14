import Foundation
import Synchronization
import TetherCore
import Testing

@testable import TetherPhysical

/// A consent the test changes as it goes, like the app's preferences.
private final class Consents: DriverConsent {
    private let udids = Mutex<Set<String>>([])

    func allow(_ udid: String) { _ = udids.withLock { $0.insert(udid) } }
    func remove(_ udid: String) { _ = udids.withLock { $0.remove(udid) } }

    func allowsDriver(onDeviceWithUDID udid: String) -> Bool { udids.withLock { $0.contains(udid) } }
    var setupHint: String { "control is not set up; open Tether and choose Set Up Control… on this device" }
    var runnerHint: String { "it needs Tether's test runner; open Tether, choose Control Settings… and add your team" }
}

@Suite("Driver consent")
struct DriverConsentPolicyTests {
    private func allows(_ policy: PhysicalBackendOptions.DriverPolicy, _ udid: String, simulator: Bool = false, team: Bool = false) -> Bool {
        PhysicalDeviceBackend.allowsDriver(policy: policy, udid: udid, isSimulator: simulator) { team }
    }

    @Test func onlyDevicesThePersonSetUpGetTheDriver() {
        let consent = Consents()
        let policy = PhysicalBackendOptions.DriverPolicy.consented(consent)
        // Not allowed until the person sets the device up, whatever the environment says.
        #expect(!allows(policy, "00000000-AAAA", team: true))
        consent.allow("00000000-AAAA")
        #expect(allows(policy, "00000000-AAAA", team: true))
        // The runner is signed with the team: without one, consent gives live input only.
        #expect(!allows(policy, "00000000-AAAA"))
        #expect(PhysicalDeviceBackend.allowsControl(policy: policy, udid: "00000000-AAAA", isSimulator: false))
        // Another device stays view only.
        #expect(!allows(policy, "00000000-BBBB", team: true))
        #expect(!PhysicalDeviceBackend.allowsControl(policy: policy, udid: "00000000-BBBB", isSimulator: false))
        // Removed: back to view only.
        consent.remove("00000000-AAAA")
        #expect(!allows(policy, "00000000-AAAA", team: true))
        #expect(!PhysicalDeviceBackend.allowsControl(policy: policy, udid: "00000000-AAAA", isSimulator: false))
        // Simulators need no consent: nothing is installed on a phone.
        #expect(allows(policy, "SIM", simulator: true))
    }

    @Test func otherPolicies() {
        #expect(!allows(.never, "DEV", team: true))
        #expect(!allows(.never, "SIM", simulator: true))
        #expect(!allows(.simulatorsOnly, "DEV", team: true))
        #expect(allows(.simulatorsOnly, "SIM", simulator: true))
        #expect(!allows(.onDemand, "DEV"))
        #expect(allows(.onDemand, "DEV", team: true))

        func controls(_ policy: PhysicalBackendOptions.DriverPolicy, simulator: Bool) -> Bool {
            PhysicalDeviceBackend.allowsControl(policy: policy, udid: "DEV", isSimulator: simulator)
        }
        #expect(!controls(.never, simulator: false))
        #expect(!controls(.never, simulator: true))
        #expect(!controls(.simulatorsOnly, simulator: false))
        #expect(controls(.simulatorsOnly, simulator: true))
        // The command-line tools that start the driver on demand may also send live input.
        #expect(controls(.onDemand, simulator: false))
    }

    @Test func agentsAreToldHowToSetControlUp() {
        let consented = PhysicalBackendOptions.DriverPolicy.consented(Consents())
        #expect(consented.setupHint.contains("Set Up Control…"))
        #expect(consented.runnerHint.contains("Control Settings…"))
        #expect(PhysicalBackendOptions.DriverPolicy.never.runnerHint == PhysicalBackendOptions.DriverPolicy.never.setupHint)
        // The command-line tools keep naming their environment variable.
        #expect(PhysicalBackendOptions.DriverPolicy.never.setupHint.contains(DriverConfiguration.teamVariable))
    }

    @Test func configurationIsReadWhenASessionOpens() {
        let team = Mutex<String?>(nil)
        let options = PhysicalBackendOptions(driverConfiguration: {
            DriverConfiguration.resolved(team: team.withLock { $0 }, bundlePrefix: nil, projectURL: nil, environment: [:])
        })
        #expect(options.driverConfiguration().developmentTeam == nil)
        team.withLock { $0 = "TEAMID0000" }
        #expect(options.driverConfiguration().developmentTeam == "TEAMID0000")
    }
}

@Suite("Driver configuration from preferences")
struct DriverConfigurationPreferenceTests {
    private let environment = [
        DriverConfiguration.teamVariable: "ENVTEAM000",
        DriverConfiguration.bundlePrefixVariable: "com.example.env",
        DriverConfiguration.projectVariable: "/tmp/Env.xcodeproj",
    ]

    @Test func preferencesWinOverTheEnvironment() {
        let copy = URL(filePath: "/tmp/Copy/TetherDriver.xcodeproj")
        let configuration = DriverConfiguration.resolved(team: "TEAMID0000", bundlePrefix: "com.example.mine", projectURL: copy, environment: environment)
        #expect(configuration.developmentTeam == "TEAMID0000")
        #expect(configuration.bundlePrefix == "com.example.mine")
        #expect(configuration.projectURL == copy)
    }

    @Test func aTeamWithoutAPrefixGetsOneOfItsOwn() {
        let configuration = DriverConfiguration.resolved(team: "TEAMID0000", bundlePrefix: "  ", projectURL: nil, environment: environment)
        #expect(configuration.bundlePrefix == "dev.tether.driver.teamid0000")
        #expect(configuration.runnerBundleID == "dev.tether.driver.teamid0000.TetherDriverUITests.xctrunner")
    }

    @Test func theEnvironmentStillWorksWithoutPreferences() {
        let configuration = DriverConfiguration.resolved(team: nil, bundlePrefix: nil, projectURL: nil, environment: environment)
        #expect(configuration.developmentTeam == "ENVTEAM000")
        #expect(configuration.bundlePrefix == "com.example.env")
        #expect(configuration.projectURL.path == "/tmp/Env.xcodeproj")
        let bare = DriverConfiguration.resolved(team: nil, bundlePrefix: nil, projectURL: nil, environment: [:])
        #expect(bare.developmentTeam == nil)
        #expect(bare.bundlePrefix == nil)
        #expect(bare.projectURL == DriverConfiguration.defaultProjectURL)
        #expect(bare.runnerBundleID == "dev.tether.driver.TetherDriverUITests.xctrunner")
    }

    @Test func bundlePrefixes() {
        #expect(DriverConfiguration.defaultBundlePrefix(forTeam: "AB12CD34EF") == "dev.tether.driver.ab12cd34ef")
        #expect(DriverConfiguration.defaultBundlePrefix(forTeam: "--") == "dev.tether.driver")
        #expect(DriverConfiguration.isValidBundlePrefix("com.example.tether"))
        #expect(DriverConfiguration.isValidBundlePrefix("com.my-company"))
        #expect(!DriverConfiguration.isValidBundlePrefix(""))
        #expect(!DriverConfiguration.isValidBundlePrefix("com..example"))
        #expect(!DriverConfiguration.isValidBundlePrefix("com.example."))
        #expect(!DriverConfiguration.isValidBundlePrefix("com.exämple"))
        #expect(!DriverConfiguration.isValidBundlePrefix("com example"))
    }

    @Test func deviceBuildsSignForTheDeviceItself() async throws {
        let configuration = DriverConfiguration(
            projectURL: URL(filePath: "/tmp/TetherDriver.xcodeproj"), derivedDataURL: URL(filePath: "/tmp/Derived"),
            developmentTeam: "TEAMID0000", bundlePrefix: "com.example.tether"
        )
        let device = DriverManager(destination: DriverDestination(udid: "00000000-AAAA", isSimulator: false), configuration: configuration)
        let arguments = try await device.buildArguments()
        #expect(arguments.contains("platform=iOS,id=00000000-AAAA"))
        #expect(arguments.contains("-allowProvisioningUpdates"))
        #expect(arguments.contains("-allowProvisioningDeviceRegistration"))

        let simulator = DriverManager(destination: DriverDestination(udid: "SIM", isSimulator: true), configuration: configuration)
        let simulatorArguments = try await simulator.buildArguments()
        #expect(simulatorArguments.contains("platform=iOS Simulator,id=SIM"))
        #expect(!simulatorArguments.contains("-allowProvisioningUpdates"))
    }
}

@Suite("Driver failure advice")
struct DriverFailureAdviceTests {
    @Test(arguments: [
        ("error: No Accounts: Add a new account in Accounts settings. (in target 'TetherDriverUITests')", "Settings › Accounts"),
        ("error: No Account for Team \"TEAMID0000\". Add a new account in Accounts settings", "Settings › Accounts"),
        ("error: Signing for \"TetherDriverUITests\" requires a development team.", "needs a team"),
        ("error: Failed Registering Bundle Identifier: The app identifier \"com.example.TetherDriverUITests.xctrunner\" cannot be registered to your development team", "bundle ID prefix"),
        ("error: No profiles for 'com.example.TetherDriverUITests.xctrunner' were found", "provisioning profile"),
        ("error: Provisioning profile \"iOS Team Provisioning Profile: *\" doesn't include the currently selected device", "provisioning profile"),
        ("error: No signing certificate \"iOS Development\" found", "Manage Certificates"),
        ("Command CodeSign failed: errSecInternalComponent", "keychain"),
        ("error: You have reached the maximum number of app IDs", "limit"),
    ])
    func buildFailures(output: String, expected: String) throws {
        let advice = try #require(DriverManager.buildFailureAdvice(output))
        #expect(advice.contains(expected))
    }

    @Test func unknownBuildFailuresHaveNoAdvice() {
        #expect(DriverManager.buildFailureAdvice("error: build input file cannot be found: '/tmp/x.swift'") == nil)
    }

    @Test(arguments: [
        ("The test runner failed to initialize for UI testing. (Underlying Error: Authentication cancelled.)", "Enable UI Automation"),
        ("Timed out while enabling automation mode.", "Enable UI Automation"),
        ("Could not launch: its profile has not been explicitly trusted by the user.", "VPN & Device Management"),
        ("error: Developer Mode is disabled on this device", "Developer Mode"),
        ("Unable to launch: the device is locked.", "Unlock"),
    ])
    func startFailures(output: String, expected: String) throws {
        let advice = try #require(DriverManager.startFailureAdvice(output))
        #expect(advice.contains(expected))
    }
}

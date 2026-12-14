import Foundation
import Testing
import TetherCore
import TetherCoreTesting
import TetherPhysical
import TetherRecording
@testable import Tether

private func scratchDefaults() -> UserDefaults {
    let name = "TetherTests-\(UUID().uuidString)"
    let defaults = UserDefaults(suiteName: name)!
    defaults.removePersistentDomain(forName: name)
    return defaults
}

@MainActor
struct ServerAddressTests {
    @Test func runningStatusShowsTheSocketWithTheHomeFolderShortened() async {
        let server = FakeAgentServer()
        let socket = URL.homeDirectory.appending(path: "Library/Application Support/Tether/mcp.sock")
        let model = ServerModel(server: server, address: socket, defaults: scratchDefaults())
        model.start()
        server.setStatus(.running(clientCount: 2))
        while model.status != .running(clientCount: 2) { await Task.yield() }
        #expect(model.addressText == "~/Library/Application Support/Tether/mcp.sock")
        #expect(model.statusText == "Running at ~/Library/Application Support/Tether/mcp.sock · 2 agents connected")
        // The Agent tab shows the two on separate lines.
        #expect(model.statusSummary == "Running · 2 agents connected")
        #expect(model.runningAddressText == "~/Library/Application Support/Tether/mcp.sock")
    }

    @Test func aStoppedServerShowsNoSocket() {
        let socket = URL.homeDirectory.appending(path: "Library/Application Support/Tether/mcp.sock")
        let model = ServerModel(server: FakeAgentServer(), address: socket, defaults: scratchDefaults())
        #expect(model.statusSummary == "Off")
        #expect(model.runningAddressText == nil)
    }

    @Test func withoutAnAddressTheStatusStaysShort() async {
        let server = FakeAgentServer()
        let model = ServerModel(server: server, defaults: scratchDefaults())
        model.start()
        server.setStatus(.running(clientCount: 1))
        while model.status != .running(clientCount: 1) { await Task.yield() }
        #expect(model.statusText == "Running · 1 agent connected")
    }
}

@MainActor
struct AgentTabTests {
    @Test func thePointerToSetupShowsOnlyBeforeAnyAgentHasBeenAtWork() {
        #expect(AgentPane.showsSetupPointer(connectedAgents: 0, hasActivity: false))
        #expect(!AgentPane.showsSetupPointer(connectedAgents: 1, hasActivity: false))
        // Between two commands of a script no agent is connected, but its calls are listed.
        #expect(!AgentPane.showsSetupPointer(connectedAgents: 0, hasActivity: true))
        #expect(!AgentPane.showsSetupPointer(connectedAgents: 2, hasActivity: true))
    }
}

@MainActor
struct ScreenshotClipboardTests {
    @Test func onByDefaultWhereAllowed() {
        let defaults = scratchDefaults()
        Preferences.register(in: defaults)
        #expect(Preferences.copiesScreenshotsToClipboard(allowed: true, in: defaults))
        defaults.set(false, forKey: Preferences.copyScreenshotsToClipboard)
        #expect(!Preferences.copiesScreenshotsToClipboard(allowed: true, in: defaults))
    }

    @Test func neverInTheDemoOrUnderTests() {
        let defaults = scratchDefaults()
        Preferences.register(in: defaults)
        defaults.set(true, forKey: Preferences.copyScreenshotsToClipboard)
        #expect(!Preferences.copiesScreenshotsToClipboard(allowed: false, in: defaults))
        // The test host runs on the demo environment.
        let environment = AppEnvironment.make(for: LaunchOptions(arguments: ["Tether"], environment: ["XCTestSessionIdentifier": "1"]))
        #expect(!environment.allowsAutomaticClipboard)
        #expect(!environment.copiesScreenshotsToClipboard())
    }
}

@MainActor
struct LaunchSelectionTests {
    private func device(_ name: String, booted: Bool = true, kind: DeviceKind = .simulator) -> DeviceDescriptor {
        DeviceDescriptor(
            id: DeviceID(rawValue: name), name: name, kind: kind, platform: .iOS, osVersion: "27.0", modelName: "iPhone",
            state: booted ? .booted : .shutdown, backendID: kind == .physical ? "physical" : "simulator"
        )
    }

    private func model() -> DeviceListModel {
        DeviceListModel(registry: DeviceRegistry(backends: []))
    }

    @Test func parsesTheArgument() {
        let defaults = scratchDefaults()
        #expect(DemoLaunchState.launchSelection(from: defaults) == nil)
        defaults.set("none", forKey: DemoLaunchState.selectKey)
        #expect(DemoLaunchState.launchSelection(from: defaults) == .nothing)
        defaults.set("TetherTest", forKey: DemoLaunchState.selectKey)
        #expect(DemoLaunchState.launchSelection(from: defaults) == .device(named: "TetherTest"))
    }

    @Test func waitsForTheNamedDeviceInsteadOfPickingAnother() {
        let list = model()
        list.selectAtLaunch(.device(named: "TetherTest"))
        // A phone listed first must not be selected (that would open a session on it).
        list.apply([device("Phone", kind: .physical)])
        #expect(list.selection == nil)
        list.apply([device("Phone", kind: .physical), device("TetherTest")])
        #expect(list.selection == DeviceID(rawValue: "TetherTest"))
        // After that the usual rules apply again.
        list.apply([device("Phone", kind: .physical)])
        #expect(list.selection == DeviceID(rawValue: "Phone"))
    }

    @Test func theNamedDeviceBeatsTheOneRememberedFromTheLastLaunch() {
        let defaults = scratchDefaults()
        let last = DeviceListModel(registry: DeviceRegistry(backends: []), store: defaults)
        last.apply([device("Phone", kind: .physical), device("TetherTest")])
        last.selection = DeviceID(rawValue: "Phone")

        let list = DeviceListModel(registry: DeviceRegistry(backends: []), store: defaults)
        list.selectAtLaunch(.device(named: "TetherTest"))
        list.apply([device("Phone", kind: .physical), device("TetherTest")])
        #expect(list.selection == DeviceID(rawValue: "TetherTest"))
        // The remembered phone must not take the selection back when the list updates.
        list.apply([device("Phone", kind: .physical), device("TetherTest")])
        #expect(list.selection == DeviceID(rawValue: "TetherTest"))
    }

    @Test func noneKeepsTheSelectionEmptyUntilTheUserPicks() {
        let list = model()
        list.selectAtLaunch(.nothing)
        list.apply([device("A"), device("B")])
        #expect(list.selection == nil)
        list.apply([device("A"), device("B"), device("C")])
        #expect(list.selection == nil)
        list.selection = DeviceID(rawValue: "B")
        list.apply([device("A")])
        #expect(list.selection == DeviceID(rawValue: "A"))
    }

    @Test func withoutAnArgumentTheFirstRunningDeviceIsSelected() {
        let list = model()
        list.apply([device("Off", booted: false), device("On")])
        #expect(list.selection == DeviceID(rawValue: "On"))
    }
}

@MainActor
struct LiveCompositionTests {
    @Test func realDevicesGetTheDriverOnlyWithConsentAndTheLiveMirrorOnUSB() throws {
        let defaults = scratchDefaults()
        let consent = DriverConsentStore(defaults: defaults)
        let options = LiveServices.physicalOptions(consent: consent, projectCopy: nil)
        guard case .consented(let policy) = options.driverPolicy else {
            Issue.record("Expected the consent policy, got \(options.driverPolicy)")
            return
        }
        #expect(!policy.allowsDriver(onDeviceWithUDID: "00008000-000A"))
        consent.grant(udid: "00008000-000A", deviceID: DeviceID("core-a"))
        #expect(policy.allowsDriver(onDeviceWithUDID: "00008000-000A"))
        #expect(options.mirror == .automatic)
        #expect(options.asksForCameraAccess)
        #expect(!options.includeSimulators)
        // The team chosen in the sheet signs the runner.
        consent.teamID = "TEAMID0000"
        #expect(options.driverConfiguration().developmentTeam == "TEAMID0000")
        #expect(options.driverConfiguration().bundlePrefix == "dev.tether.driver.teamid0000")
    }

    @Test func recordingOptionsFollowTheCaptureSettings() {
        let defaults = scratchDefaults()
        Preferences.register(in: defaults)
        #expect(LiveServices.recordingOptions(defaults: defaults).container == .mp4)
        #expect(LiveServices.recordingOptions(defaults: defaults).directory == Preferences.defaultRecordingFolder)
        defaults.set(MovieFormat.mov.rawValue, forKey: Preferences.recordingFormat)
        defaults.set("/tmp/TetherRecordings", forKey: Preferences.recordingFolder)
        let options = LiveServices.recordingOptions(defaults: defaults)
        #expect(options.container == .mov)
        #expect(!options.writeIndex)
        IndexedRecordingService.$writesIndex.withValue(true) {
            #expect(LiveServices.recordingOptions(defaults: defaults).writeIndex)
        }
        #expect(options.directory.path(percentEncoded: false).hasPrefix("/tmp/TetherRecordings"))
    }

    @Test func inputReasonOnlyWhenTouchIsMissing() {
        #expect(MirrorModel.inputUnavailableReason(kind: .physical, capabilities: [.touch, .display]) == nil)
        let physical = MirrorModel.inputUnavailableReason(kind: .physical, capabilities: [.display])
        #expect(physical?.contains("Set Up Control…") == true)
        #expect(MirrorModel.inputUnavailableReason(kind: .simulator, capabilities: [.display]) == "This device doesn’t accept input.")
    }

    @Test func deviceTabsNeedASession() {
        #expect(InspectorTab.allCases.filter(\.needsSession) == [.settings, .apps, .reports, .network, .build, .actions, .accessibility])
    }
}

@MainActor
struct InspectorTabArgumentTests {
    @Test func namesATabOutsideTheTestHost() {
        let defaults = scratchDefaults()
        let live = LaunchOptions(arguments: ["Tether"], environment: [:])
        #expect(DemoLaunchState.initialInspectorTab(options: live, defaults: defaults) == nil)
        defaults.set("reports", forKey: DemoLaunchState.inspectorTabKey)
        #expect(DemoLaunchState.initialInspectorTab(options: live, defaults: defaults) == .reports)
        let testHost = LaunchOptions(arguments: ["Tether"], environment: ["XCTestSessionIdentifier": "1"])
        #expect(DemoLaunchState.initialInspectorTab(options: testHost, defaults: defaults) == nil)
        defaults.set("nonsense", forKey: DemoLaunchState.inspectorTabKey)
        #expect(DemoLaunchState.initialInspectorTab(options: live, defaults: defaults) == nil)
    }
}

@MainActor
struct AppearanceArgumentTests {
    @Test func lightOrDarkOutsideTheTestHost() {
        let defaults = scratchDefaults()
        let live = LaunchOptions(arguments: ["Tether"], environment: [:])
        #expect(DemoLaunchState.appearanceName(options: live, defaults: defaults) == nil)
        defaults.set("Light", forKey: DemoLaunchState.appearanceKey)
        #expect(DemoLaunchState.appearanceName(options: live, defaults: defaults) == .aqua)
        defaults.set("dark", forKey: DemoLaunchState.appearanceKey)
        #expect(DemoLaunchState.appearanceName(options: live, defaults: defaults) == .darkAqua)
        let testHost = LaunchOptions(arguments: ["Tether"], environment: ["XCTestSessionIdentifier": "1"])
        #expect(DemoLaunchState.appearanceName(options: testHost, defaults: defaults) == nil)
    }
}

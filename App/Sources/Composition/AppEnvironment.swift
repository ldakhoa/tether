import Foundation
import TetherCore
import TetherCoreTesting
import TetherHost
import TetherInspector
import TetherInspectorTesting
import TetherLookin
import TetherRemoteHost
import TetherViewProbe
import TetherWebInspector

/// What Set Up Control… works with: who consented, which teams can sign, and the service that
/// builds, starts and removes the test runner.
@MainActor
struct DeviceControlServices {
    let consent: DriverConsentStore
    let teams: any SigningTeamSource
    let service: any DeviceControlService
}

/// The services the UI talks to. Built once at launch.
@MainActor
final class AppEnvironment {
    let registry: DeviceRegistry
    let agentServer: any AgentServer
    /// Where agents reach the server: its Unix socket. Shown in the UI.
    let serverAddress: URL?
    let approvals: ApprovalCenter
    /// Visual reviews and live `request_review` calls shared with the agent server.
    let reviewCenter: ReviewCenter
    /// What agents ask the person to do on a device (`request_user`), and what the prompt
    /// watcher sees that needs them.
    let handoffs: HandoffCenter
    /// Settings ▸ Automation: unlocks devices and enters their saved passcodes when the person
    /// allows it. Its saved passcodes are in memory unless the live app passes the Keychain's.
    let automation: DeviceAutomation
    /// Where the remote control keys and the saved passcodes are kept: memory in the demo and
    /// under tests, else the Keychain or, in a build signed ad hoc, a file and memory.
    let secretStorage: SecretStorage
    /// The passcodes of the mirror's Unlock keypad, for the banner. Nil when it keeps none.
    let keypadPasscodes: (any RequestPasscodes)?
    /// The Mac's notification centre for those requests. Silent in the demo and under tests,
    /// which never ask for permission or post.
    let handoffNotifications: any HandoffNotificationCenter
    /// The Dock icon and the sound that call the person to a request while Tether is in the
    /// background. Silent in the demo and under tests, which never bounce the Dock or play sounds.
    let attention: any UserAttention
    /// Screen recording, shared with the agent server.
    let recording: (any RecordingService)?
    /// Build & Run, for the inspector's Build tab. Nil hides nothing: the tab says it is unavailable.
    let buildService: (any BuildService)?
    let buildSettings: any BuildSettingsStore
    /// Every Xcode build on this Mac, for the Build tab's history; the `build_history` agent tool
    /// reads the same store. Nil hides the history.
    let buildHistory: (any BuildHistoryService)?
    /// One history model for the app, so its period and scheme stay when the device changes.
    private(set) lazy var buildHistoryModel: BuildHistoryModel? = buildHistory.map { BuildHistoryModel(service: $0) }
    /// Saved push payloads and links, and what the App Actions tab remembers per device.
    let appActions: any AppActionsStore
    /// The Accessibility tab's audit and VoiceOver navigator; the live one runs the same core code
    /// as the `accessibility_audit` agent tool. Nil: the tab says it is unavailable.
    let accessibility: (any AccessibilityService)?
    /// Explains crash reports in the inspector's Reports tab.
    let reportSummarizer: (any ReportSummarizer)?
    /// Records devices' HTTP and HTTPS traffic, for the inspector's Network tab and the agent
    /// tools. Nil: the tab says capture is unavailable.
    let networkCapture: (any NetworkCaptureService)?
    /// The app's one connection to LookinServer in running apps, shared by the agent's
    /// `lookin_*` tools and any view inspector in the UI (LookinServer serves one client at a
    /// time). Nil in the demo and under tests.
    let lookin: LookinClient?
    /// Serves the devices to paired iPhones and iPads (Settings ▸ Remote). A fake in the demo and
    /// under tests, which never touch the network, the Keychain or a file of secrets.
    let remoteControl: any RemoteControlService
    let fleet: FleetHosting?
    /// Connects Claude Code, Codex, Cursor, VS Code and Antigravity for the person. A fake in the
    /// demo and under tests, which never run their CLIs, open their links or edit their settings.
    let agentConnections: any AgentConnectionService
    /// Run before the app quits, e.g. to take simulators off the capture proxy.
    let prepareToQuit: (@Sendable () async -> Void)?
    /// False in the demo and under tests: nothing they do may reach the Mac's clipboard on its own.
    let allowsAutomaticClipboard: Bool
    /// What Send Clipboard reads and Get Clipboard writes: the Mac's clipboard in the live app,
    /// one held in memory in the demo and under tests.
    let clipboard: any TextClipboard
    /// Set Up Control… for real iPhones and iPads. Nil in the demo and under tests, which never
    /// build or install the test runner.
    let deviceControl: DeviceControlServices?
    /// The real devices on which the test runner is starting, where iOS may ask for the passcode
    /// first. Nil in the demo and under tests.
    let startingRunners: (@Sendable () -> AsyncStream<Set<DeviceID>>)?
    /// Settings ▸ General ▸ Open at Login. A fake in the demo and under tests, which never
    /// register the app as a login item.
    let loginItems: any LoginItemService
    /// Where Build & Run builds (Settings ▸ Advanced ▸ Build Cache). The demo and tests get a
    /// folder of their own in the temporary folder, so they never clear the real one.
    let buildCacheFolder: URL
    /// Which watch simulators are paired with which iPhone simulators, for the Info tab. Nil in
    /// the demo and under tests, which never run simctl.
    let simulatorPairs: (@Sendable () async -> [SimulatorPair])?
    /// What the agent server's window tools act through (`select_device`, the mirroring tools and
    /// `remove_device_from_list`); `AppModel` connects it to its models. Nil in the demo and
    /// under tests, whose server has no tools.
    let windowControl: AgentWindowRelay?
    /// What the agent server's settings and diagnostics tools act through
    /// (`get_tether_settings`, `set_tether_setting`, `export_diagnostics`); `AppModel` connects it
    /// to its models. Nil in the demo and under tests, whose server has no tools.
    let appControl: AgentAppRelay?
    /// Settings ▸ Agents ▸ Goals: turns `run_goal` on and off in the running server. Nil in the
    /// demo and under tests, where the switch stays off (`DemoRunGoalControl` lists the agents).
    let runGoal: (any RunGoalControl)?
    /// Inspect Web Views… and `open_web_inspector`: the Web Views and Web Inspector windows. Nil
    /// in the demo and under tests, which never reach the simulators' inspector service; the menu
    /// item is then disabled.
    let webInspector: WebInspectorUI?
    /// Inspect Views…: the View Inspector windows. Made from `lookin`, `viewProbe` and the devices'
    /// sessions (for accessibility elements) unless one is passed; the demo passes one that shows a
    /// made-up screen. Nil under tests that pass neither; the menu item is then disabled.
    let viewInspector: ViewInspectorUI?

    init(
        registry: DeviceRegistry,
        agentServer: any AgentServer,
        serverAddress: URL? = nil,
        approvals: ApprovalCenter,
        reviewCenter: ReviewCenter? = nil,
        handoffs: HandoffCenter? = nil,
        automation: DeviceAutomation? = nil,
        secretStorage: SecretStorage = .memory,
        keypadPasscodes: (any RequestPasscodes)? = nil,
        handoffNotifications: (any HandoffNotificationCenter)? = nil,
        attention: (any UserAttention)? = nil,
        recording: (any RecordingService)? = nil,
        buildService: (any BuildService)? = nil,
        buildSettings: (any BuildSettingsStore)? = nil,
        buildHistory: (any BuildHistoryService)? = nil,
        appActions: (any AppActionsStore)? = nil,
        accessibility: (any AccessibilityService)? = nil,
        reportSummarizer: (any ReportSummarizer)? = nil,
        networkCapture: (any NetworkCaptureService)? = nil,
        lookin: LookinClient? = nil,
        remoteControl: (any RemoteControlService)? = nil,
        fleet: FleetHosting? = nil,
        agentConnections: (any AgentConnectionService)? = nil,
        prepareToQuit: (@Sendable () async -> Void)? = nil,
        allowsAutomaticClipboard: Bool = false,
        clipboard: (any TextClipboard)? = nil,
        deviceControl: DeviceControlServices? = nil,
        startingRunners: (@Sendable () -> AsyncStream<Set<DeviceID>>)? = nil,
        loginItems: (any LoginItemService)? = nil,
        buildCacheFolder: URL? = nil,
        simulatorPairs: (@Sendable () async -> [SimulatorPair])? = nil,
        webInspector: (any WebInspectorService)? = nil,
        viewInspector: ViewInspectorUI? = nil,
        viewProbe: (any ViewProbeService)? = nil,
        windowControl: AgentWindowRelay? = nil,
        appControl: AgentAppRelay? = nil,
        runGoal: (any RunGoalControl)? = nil
    ) {
        self.registry = registry
        self.agentServer = agentServer
        self.serverAddress = serverAddress
        self.approvals = approvals
        let resolvedClipboard = clipboard ?? MemoryClipboard()
        self.reviewCenter = reviewCenter ?? ReviewCenter(service: InMemoryReviewService(), clipboard: resolvedClipboard)
        self.handoffs = handoffs ?? HandoffCenter()
        self.automation = automation ?? DeviceAutomation(
            store: InMemoryPasscodeStore(), person: self.handoffs, unlockers: { _ in nil }
        )
        self.secretStorage = secretStorage
        self.keypadPasscodes = keypadPasscodes
        self.handoffNotifications = handoffNotifications ?? SilentHandoffNotificationCenter()
        self.attention = attention ?? SilentUserAttention()
        self.recording = recording
        self.buildService = buildService
        self.buildSettings = buildSettings ?? InMemoryBuildSettingsStore()
        self.buildHistory = buildHistory
        self.appActions = appActions ?? InMemoryAppActionsStore()
        self.accessibility = accessibility
        self.reportSummarizer = reportSummarizer
        self.networkCapture = networkCapture
        self.lookin = lookin
        self.remoteControl = remoteControl ?? FakeRemoteControl()
        self.fleet = fleet
        self.agentConnections = agentConnections ?? FakeAgentConnectionService()
        self.prepareToQuit = prepareToQuit
        self.allowsAutomaticClipboard = allowsAutomaticClipboard
        self.clipboard = resolvedClipboard
        self.deviceControl = deviceControl
        self.startingRunners = startingRunners
        self.loginItems = loginItems ?? FakeLoginItemService()
        self.buildCacheFolder = buildCacheFolder
            ?? FileManager.default.temporaryDirectory.appending(path: "Tether Demo Builds", directoryHint: .isDirectory)
        self.simulatorPairs = simulatorPairs
        self.windowControl = windowControl
        self.appControl = appControl
        self.runGoal = runGoal
        self.webInspector = webInspector.map { WebInspectorUI(service: $0, registry: registry) }
        self.viewInspector = viewInspector
            ?? lookin.map { ViewInspectorUI(source: .lookin($0), registry: registry, viewProbe: viewProbe) }
    }

    /// Whether saving a screenshot copies it too, from the setting and `allowsAutomaticClipboard`.
    func copiesScreenshotsToClipboard() -> Bool {
        Preferences.copiesScreenshotsToClipboard(allowed: allowsAutomaticClipboard)
    }

    /// In-memory devices and a server that only reports what it is told. Outside the unit-test
    /// host every tab shows Lakeside, the app on the demo's devices (`LakesideContent`); the test
    /// host keeps the fakes' own content.
    static func demo() -> AppEnvironment {
        if DemoContent.wantsDuo() { DemoContent.useXcodesFoldableModel() }
        let lakeside = DemoContent.showsLakeside()
        return AppEnvironment(
            registry: DeviceRegistry(backends: [DemoContent.backend()]),
            agentServer: FakeAgentServer(),
            serverAddress: Tether.mcpSocketURL,
            approvals: ApprovalCenter(),
            recording: DemoRecordingService(),
            buildService: lakeside ? LakesideContent.buildService() : FakeBuildService(),
            buildSettings: lakeside ? LakesideContent.buildSettings(for: Lakeside.devices()) : InMemoryBuildSettingsStore(),
            buildHistory: lakeside ? LakesideContent.buildHistory() : FakeBuildHistoryService.demo(),
            appActions: lakeside ? LakesideContent.appActions() : InMemoryAppActionsStore.demo(),
            accessibility: lakeside ? LakesideContent.accessibility(appearance: DemoContent.deviceAppearance()) : FakeAccessibilityService.demo(),
            networkCapture: demoNetworkCapture(lakeside: lakeside),
            remoteControl: FakeRemoteControl.demo(),
            agentConnections: FakeAgentConnectionService.demo(),
            allowsAutomaticClipboard: false,
            // The unit-test host runs the demo too; its windows never show.
            viewInspector: ViewInspectorUI(
                source: lakeside
                    ? Lakeside.viewSnapshotSource(appearance: DemoContent.deviceAppearance()).map { .fixed($0) } ?? .demo
                    : .demo,
                showsWindows: !LaunchOptions.current.isTestHost)
        )
    }

    /// A capture service that already holds sample traffic for the demo's running devices, and
    /// is capturing with 3G network conditions: Lakeside's bookings outside the test host.
    private static func demoNetworkCapture(lakeside: Bool) -> FakeNetworkCaptureService {
        let service = FakeNetworkCaptureService()
        if lakeside {
            let setsUpPhone = DemoContent.wantsNetworkSetup()
            for device in Lakeside.devices() + [Lakeside.duo(), Lakeside.watch(), Lakeside.emulator()]
            where !(setsUpPhone && device.id == Lakeside.phoneID) {
                LakesideContent.loadTraffic(
                    into: service, for: device.id, platform: device.platform == .android ? "android" : "ios")
            }
            if setsUpPhone { service.loadSamplePhoneSetup(for: Lakeside.phoneID) }
            return service
        }
        for device in FakeBackend.sampleDevices() where device.isBooted {
            service.loadSampleTraffic(for: device.id)
            service.loadSampleConditions(for: device.id)
        }
        return service
    }

    /// The demo for `--demo` and the test host; otherwise the live services, keeping secrets
    /// where the running app's signature allows without asking (`SecretStorage`).
    static func make(
        for options: LaunchOptions,
        signature: any CodeSignatureReader = SecurityCodeSignatureReader()
    ) -> AppEnvironment {
        if options.usesDemo { return demo() }
        return makeLiveEnvironment(secrets: SecretStorage.choose(for: options, signature: signature.runningSigningKind()))
    }
}

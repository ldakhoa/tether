import Foundation
import OSLog
import TetherAgent
import TetherAndroid
import TetherCore
import TetherInspector
import TetherLookin
import TetherPhysical
import TetherPrompts
import TetherRecording
import TetherRemoteHost
import TetherSimulator
import TetherViewProbe
import TetherWebInspector

/// Builds the environment the shipping app runs against.
///
/// - Parameter secrets: where the remote control keys and the saved passcodes are kept.
@MainActor
func makeLiveEnvironment(secrets: SecretStorage) -> AppEnvironment {
    // What the person chose ahead of time (Settings ▸ Agents ▸ Safety) is kept in the preferences.
    let approvals = ApprovalCenter(policy: ApprovalPolicy(store: .standard))
    let handoffs = HandoffCenter()
    // Real iPhones and iPads get the test runner only after the person sets up control.
    let consent = DriverConsentStore()
    let physical = PhysicalDeviceBackend(options: LiveServices.physicalOptions(consent: consent, projectCopy: .live()))
    let backends = liveBackends(physical: physical)
    let registry = DeviceRegistry(backends: backends)
    let fleet = FleetHost()
    // A Tether that crashed, or was killed, left its temporary simulators on the record: delete them
    // now, by id. A running Tether's are never touched (the record names who made each).
    Task.detached { await TemporarySimulatorRecord.standard.deleteLeftovers(using: registry) }
    let control = LiveDeviceControlService(registry: registry, backend: physical, consent: consent)
    let version = Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String
    // One recorder for the mirror's record button and the agent's start_recording, so either
    // side sees and can stop what the other started.
    let recorder = SurfaceRecorder(options: { LiveServices.recordingOptions() }, deviceFrame: LiveServices.recordingFrame)
    let recording = IndexedRecordingService(recorder)
    let rollingBuffer = RollingBufferStore(registry: registry)
    // One capture service for the Network tab and the agent's network tools, so either side
    // sees what the other captured. Nil when the proxy engine cannot start.
    let network = try? ProxyNetworkCaptureService()
    // One Lookin client for the agent's view inspection tools and any inspector in the UI:
    // LookinServer serves a single client per app.
    let lookin = LookinClient()
    // Build & Run in the window and the agent's build_and_run build into the same folder, which
    // Settings ▸ Advanced shows and clears.
    let builds = BuildCache.defaultFolder
    // The core's folders follow the running build, so a Debug build never writes the release's.
    let buildHistoryStore = LiveBuildHistoryService.defaultStoreURL(for: Tether.identity)
    let reviewsFolder = Tether.identity.reviewsDirectory()
    let clipboard = SystemClipboard()
    let reviewService = LiveReviewService(folder: reviewsFolder)
    let reviewCenter = ReviewCenter(service: reviewService, clipboard: clipboard)
    // select_device, the mirroring tools and remove_device_from_list act on the app's models.
    let window = AgentWindowRelay()
    // get_tether_settings, set_tether_setting and export_diagnostics act on the app's settings and
    // diagnostics; they work headless too.
    let appControl = AgentAppRelay()
    // Settings ▸ Automation: unlocks a locked device before an agent's input reaches it, and
    // answers its passcode prompt, with the passcode saved in the Keychain (in memory in a build
    // signed ad hoc), when the person allows it; else the person is asked, as before.
    let automation = DeviceAutomation(
        mode: Preferences.automationMode(), store: secrets.passcodeStore(), person: handoffs,
        unlockers: LiveServices.unlockers(registry: registry)
    )
    // One inspector client for the agent's web view tools and the Web Inspector window, so they
    // share a page's one inspector connection.
    let webInspector = WebInspectorClient()
    let server = TetherAgentServer(
        registry: registry,
        approvals: approvals,
        // request_user: a banner over the device, a mark in the sidebar and the menu bar, and a
        // notification when the person is not looking.
        handoff: automation,
        recording: recording,
        rollingBuffer: rollingBuffer,
        inputObserver: { deviceID, input in
            let kind = RecordingInputEvent.Kind(rawValue: input.kind.rawValue) ?? .other
            let event = RecordingInputEvent(
                timestamp: input.timestamp, kind: kind, action: input.action, summary: input.action,
                x: input.point.map { Double($0.x) }, y: input.point.map { Double($0.y) },
                endTimestamp: input.endTimestamp,
                endX: input.endPoint.map { Double($0.x) }, endY: input.endPoint.map { Double($0.y) }
            )
            await recorder.recordEvent(event, deviceID: deviceID)
            await rollingBuffer.recordEvent(event, deviceID: deviceID)
        },
        serverVersion: version ?? "0",
        options: TetherAgentServer.Options(
            // Settings ▸ MCP can turn the lookin_* tools off; read once, at launch.
            derivedDataFolder: builds,
            cachesFolder: Tether.identity.cachesDirectory(),
            lookin: Preferences.offersLookinTools() ? lookin : nil,
            network: network,
            // get_alert and handle_alert read an iOS device's tree for permission prompts.
            prompts: PromptRecognizer(),
            // list_webviews and the tools after it read Safari tabs and inspectable web views
            // on booted simulators.
            webInspector: webInspector,
            window: window,
            app: appControl,
            // start_browser_pairing turns remote control in a web browser on for this run.
            browser: appControl,
            deviceHolds: fleet,
            // `tether headless`: no window tools, and the instructions say nobody sees a mirror.
            headless: LaunchOptions.current.headless != nil,
            screenGate: automation,
            jevScope: { Preferences.jevScope() },
            jevAPIKey: { try await Preferences.jevKeys.apiKey() },
            buildHistoryStore: buildHistoryStore,
            reviewsFolder: reviewsFolder,
            reviews: reviewCenter,
            // Settings ▸ Agents ▸ Goals; the switch changes it while the server runs. The
            // overrides file is this build's own (the Debug app's is apart from the release's).
            runGoal: Preferences.runsGoals(),
            runGoalConfig: Tether.identity.bundleSupportDirectory().appending(path: "run-goal.json")
        )
    )
    reviewService.attach(server: server)
    // Settings ▸ Remote: serves the same devices to paired iPhones and iPads. Off until the person
    // turns it on; the Keychain is read only then. A paired browser's debugging panel calls the
    // core's short list of remote tools through the agent server (Settings ▸ Remote can turn it
    // off).
    // A paired browser's Agent tab and MCP pill follow the agent server through this feed, made now
    // so a browser that pairs later still gets the calls agents made before it.
    let agents = AgentActivityFeed(
        server: server, address: server.socketURL, helper: AgentSetup.executableURL(inAppBundle: Bundle.main.bundleURL)
    )
    let browserTools = BrowserJevSettings(
        AgentToolRunner(server: server), keys: Preferences.jevKeys,
        read: { Preferences.jevScope() },
        write: { UserDefaults.standard.set($0, forKey: Preferences.jevEnabled) }
    )
    let remote = LiveRemoteControl(
        registry: registry, store: secrets.remoteStore(), toolRunner: browserTools, agents: agents
    )
    let prepareToQuit: @Sendable () async -> Void = {
        // Disconnects paired devices and stops advertising.
        remote.stop()
        // The fleet's device sessions end and are cleaned up alongside the rest: that can take
        // longer than quitting waits, and must not hold up taking simulators off the proxy.
        async let fleetStopped: Void = fleet.stop(quitting: true)
        await rollingBuffer.stopAll()
        // Takes simulators off the proxy, so none is left pointing at a port that is gone.
        if let network { _ = await network.stopAllCaptures() }
        // Frees the apps for the Lookin app or another client.
        await lookin.disconnectAll()
        // Simulators an agent made as temporary go with the app, by id. Quitting waits only a few
        // seconds for this; what it misses stays on the record and goes at the next launch.
        await TemporarySimulatorRecord.standard.deleteOwn(using: registry)
        // Settings ▸ General ▸ Shut Down Simulators When Tether Quits.
        if Preferences.stopsSimulatorsOnQuit() {
            let running = await registry.refresh().filter { $0.kind == .simulator && $0.isBooted }
            await withTaskGroup(of: Void.self) { group in
                for device in running {
                    group.addTask { try? await registry.shutdown(device.id) }
                }
            }
        }
        await fleetStopped
    }
    // `tether headless --no-notifications` posts none, and asks for no permission.
    let notifications: any HandoffNotificationCenter = LaunchOptions.current.headless?.postsNotifications == false
        ? SilentHandoffNotificationCenter()
        : SystemHandoffNotificationCenter()
    return AppEnvironment(
        registry: registry,
        agentServer: server,
        serverAddress: server.socketURL,
        approvals: approvals,
        reviews: reviewService,
        reviewCenter: reviewCenter,
        handoffs: handoffs,
        automation: automation,
        secretStorage: secrets,
        handoffNotifications: notifications,
        attention: SystemUserAttention(),
        recording: recording,
        buildService: XcodeBuildService(derivedDataFolder: builds),
        buildSettings: UserDefaultsBuildSettingsStore(),
        buildHistory: LiveBuildHistoryService(storeURL: buildHistoryStore, buildsFolder: builds),
        appActions: UserDefaultsAppActionsStore(),
        accessibility: LiveAccessibilityService(server: server),
        reportSummarizer: CrashReportSummarizer(),
        networkCapture: network,
        lookin: lookin,
        remoteControl: remote,
        fleet: .live(
            host: fleet, backends: backends.filter { $0 is SimulatorBackend || $0 is AndroidBackend },
            registry: registry, server: server
        ),
        agentConnections: LiveAgentConnectionService.live(),
        prepareToQuit: prepareToQuit,
        allowsAutomaticClipboard: true,
        clipboard: clipboard,
        deviceControl: DeviceControlServices(consent: consent, teams: XcodeAccountTeams(), service: control),
        loginItems: SystemLoginItemService(),
        buildCacheFolder: builds,
        simulatorPairs: SimulatorPairs.live,
        webInspector: webInspector,
        // The View Inspector's Relaunch to Inspect: Tether's view probe, inserted only then.
        viewProbe: ViewProbeClient(),
        windowControl: window,
        appControl: appControl,
        runGoal: server
    )
}

func liveBackends(physical: PhysicalDeviceBackend) -> [any DeviceBackend] {
    // A slim boot that a crashed Tether left half done would make the next boot slim too.
    SimulatorSlimBoot.recoverInterruptedBoots()
    // Android emulators and real Android devices (USB / Wireless Debugging), when this Mac has the
    // Android SDK / platform-tools. Without them the backends list nothing; the sidebar does not
    // ask anyone to install them (`BackendStatus.isQuietWhenUnavailable`), and the reason goes to
    // the log once.
    let android = AndroidBackend()
    let androidPhysical = AndroidPhysicalBackend()
    Task.detached(priority: .utility) {
        if case .unavailable(let reason, let recovery) = await android.availability() {
            Logger(subsystem: Tether.identity.loggerSubsystem, category: "Android")
                .info("Android emulators are off: \(reason, privacy: .public) \(recovery ?? "", privacy: .public)")
        }
        if case .unavailable(let reason, let recovery) = await androidPhysical.availability() {
            Logger(subsystem: Tether.identity.loggerSubsystem, category: "Android")
                .info("Real Android devices are off: \(reason, privacy: .public) \(recovery ?? "", privacy: .public)")
        }
    }
    let simulators = SimulatorBackend()
    // Xcode's model of the foldable iPhone, which the mirror draws it with, ships in the same
    // Xcode as the simulators. Demo mode and the tests never set this, so they draw it in 2D.
    Task.detached(priority: .utility) {
        guard let developer = await simulators.resolvedDeveloperDirectory() else { return }
        await MainActor.run { FoldableModelLocator.developerDirectory = developer }
    }
    return [simulators, physical, androidPhysical, android]
}

enum LiveServices {
    /// What unlocks each device for Automation: adb on an Android emulator, the input driver on a
    /// real iPhone or iPad that has one. Simulators have no passcode.
    static func unlockers(registry: DeviceRegistry) -> DeviceAutomation.UnlockerSource {
        { id in
            guard let session = try? await registry.session(for: id) else { return nil }
            if let android = session as? AndroidSession { return AndroidUnlocker(session: android) }
            let device = session.device
            if device.kind == .physical, device.platform == .iOS || device.platform == .iPadOS,
               session.capabilities.isSuperset(of: [.touch, .uiTree]) {
                return KeypadUnlocker(session: session)
            }
            return nil
        }
    }

    /// Real iPhones and iPads. Input needs an XCUITest runner installed on the device, which
    /// Tether does only on devices the person set up (Set Up Control…), signed with the team
    /// they chose and built from the project the app carries. On USB the mirror is the live
    /// screen-capture stream, which macOS puts behind camera access and asks about the first
    /// time such a device is opened; over Wi-Fi, or without that access, it is the screenshot loop.
    static func physicalOptions(consent: DriverConsentStore, projectCopy: DriverProjectCopy?) -> PhysicalBackendOptions {
        PhysicalBackendOptions(
            includeSimulators: false,
            driverPolicy: .consented(consent),
            // Read when a session opens on a device with consent; copies the project then.
            driverConfiguration: { consent.configuration(projectURL: try? projectCopy?.prepare()) },
            mirror: .automatic,
            asksForCameraAccess: true
        )
    }

    /// The recorder's options from the Capture settings, read when each recording starts.
    @Sendable static func recordingOptions(defaults: UserDefaults = .standard) -> RecordingOptions {
        let format = Preferences.recordingFormat(in: defaults)
        return RecordingOptions(
            container: format == .mov ? .mov : .mp4,
            directory: Preferences.recordingFolder(in: defaults),
            includesDeviceFrame: defaults.bool(forKey: Preferences.recordingsIncludeFrame),
            frameBackground: FramedCaptureSettings.background(format: format, in: defaults),
            writeIndex: IndexedRecordingService.writesIndex
        )
    }

    /// The device drawn around a recording's screen, for the Capture setting that asks for it.
    @Sendable static func recordingFrame(device: DeviceDescriptor, info: DisplayInfo) async -> RecordingFrame? {
        await MainActor.run {
            DeviceFrameRenderer.recordingFrame(for: device, info: info, dark: DeviceFrameRenderer.prefersDark)
        }
    }
}

/// The Rust core's crash summary, for the Reports tab.
struct CrashReportSummarizer: ReportSummarizer {
    func summary(of report: Data) -> String? {
        CrashSummary.summarize(report)?.text
    }
}

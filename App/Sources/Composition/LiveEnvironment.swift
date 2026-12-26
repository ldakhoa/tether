import Foundation
import OSLog
import Synchronization
import TetherAgent
import TetherAndroid
import TetherCore
import TetherHost
import TetherInspector
import TetherPhysical
import TetherRecording
import TetherRemoteHost
import TetherSimulator
import TetherViewProbe

/// The browsers and devices paired with this Mac, for the host that is made before them.
private final class PairedBrowsers: Sendable {
    let remote = Mutex<LiveRemoteControl?>(nil)

    func isUsing(_ id: DeviceID) async -> Bool {
        await remote.withLock { $0 }?.isUsing(id) == true
    }
}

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
    let adbServer = Broadcaster<Bool>(delivery: .latestOnly, replaysLatest: true)
    let backends = liveBackends(physical: physical, adbServer: adbServer)
    let registry = DeviceRegistry(backends: backends)
    let fleet = FleetHost()
    // A Tether that crashed, or was killed, left its temporary simulators on the record: delete them
    // now, by id. A running Tether's are never touched (the record names who made each).
    Task.detached { await TemporarySimulatorRecord.standard.deleteLeftovers(using: registry) }
    let control = LiveDeviceControlService(registry: registry, backend: physical, consent: consent)
    let version = Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String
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
        unlockers: DeviceAutomation.unlockers(registry: registry)
    )
    // Remote control is made after the host, whose agent server runs its tools.
    let browsers = PairedBrowsers()
    let keepsPasscodes = secrets == .keychain
    // A build that forgets the passcodes when it quits forgets this too.
    let passcodeAccess = SavedPasscodeAccess(
        keepsPasscodes ? UserDefaults.standard.dictionary(forKey: Preferences.remoteBrowserPasscodeGrants) as? SavedPasscodeAccess.Record ?? [:] : [:],
        allowsAll: { Preferences.allowsBrowserSavedPasscodes() }
    ) { record in
        guard keepsPasscodes else { return }
        UserDefaults.standard.set(record.isEmpty ? nil : record, forKey: Preferences.remoteBrowserPasscodeGrants)
    }
    automation.setOnPasscodeForgotten { passcodeAccess.revoke(device: $0) }
    // The keypad and Automation each keep a passcode for a device, probably the same one: when one
    // did not work, the other is not sent after it.
    if keepsPasscodes {
        automation.setOnPasscodeFailed { await MirrorPasscode.shared.distrust($0) }
        Task {
            await MirrorPasscode.shared.setOnDoubtful { automation.distrustPasscode(of: $0) }
            await MirrorPasscode.shared.setOnForgotten { passcodeAccess.revoke(device: $0) }
        }
    }
    // The same passcodes as the mirror's Unlock keypad, for agents, browsers and `tether unlock`.
    let unlockers = DeviceAutomation.unlockers(registry: registry)
    let keypad = PasscodeUnlock(registry: registry, store: keepsPasscodes ? .shared : nil)
    let keypadPasscodes = keepsPasscodes ? KeypadPasscodes(store: MirrorPasscode.shared, unlockers: unlockers) : nil
    let prompts = PasscodePrompts(list: handoffs, unlockers: unlockers)
    Task { await keypad.setPrompts(prompts) }
    let unlock = AppDeviceUnlock(keypad: keypad, automation: automation)
    let headless = LaunchOptions.current.headless
    // The server starts with the app's models, a moment from now. Until then agents wait for it.
    let startsListening = ServerModel.startsAtLaunch(defaults: .standard, alwaysOn: headless != nil)
    let host = TetherHost(
        registry: registry, approvals: approvals, handoff: automation,
        recordingOptions: { LiveServices.recordingOptions() }, deviceFrame: LiveServices.recordingFrame,
        serverVersion: version ?? "0", helper: AgentSetup.executableURL(inAppBundle: Bundle.main.bundleURL)
    ) { options in
        options.derivedDataFolder = builds
        options.cachesFolder = Tether.identity.cachesDirectory()
        if !Preferences.offersLookinTools() { options.lookin = nil }
        options.window = window
        options.app = appControl
        options.browser = appControl
        options.deviceHolds = fleet
        options.deviceInUse = { await browsers.isUsing($0) }
        // Headless runs retain the app's automation and settings without the window tools.
        options.headless = headless != nil
        options.startsListening = startsListening
        options.screenGate = automation
        options.unlock = unlock
        options.jevScope = { Preferences.jevScope() }
        options.jevAPIKey = { try await Preferences.jevKeys.apiKey() }
        options.buildHistoryStore = buildHistoryStore
        options.reviewsFolder = reviewsFolder
        options.reviews = reviewCenter
        options.runGoal = Preferences.runsGoals()
        options.runGoalConfig = Tether.identity.bundleSupportDirectory().appending(path: "run-goal.json")
    }
    let server = host.agentServer
    reviewService.attach(server: server)
    // The page shows the same requests as the app and answers them. A headless run without a
    // terminal or notifications asks nobody.
    let requests = headless.map { $0.hasTerminal || $0.postsNotifications } ?? true
        ? BrowserRequests(HostPersonRequests(registry: registry, list: handoffs, passcodes: AutomationPasscodes(
            automation: automation, keypad: keypadPasscodes
        )), access: passcodeAccess)
        : nil
    let browserTools = BrowserJevSettings(
        AgentToolRunner(server: server, unlock: BrowserUnlock(
            // Headless, nobody sees a request to unlock the device.
            registry: registry, person: headless == nil ? handoffs : nil, unlock: unlock, access: passcodeAccess
        ), requests: requests), keys: Preferences.jevKeys,
        read: { Preferences.jevScope() },
        write: { UserDefaults.standard.set($0, forKey: Preferences.jevEnabled) }
    )
    let remote = LiveRemoteControl(
        registry: registry, store: secrets.remoteStore(), toolRunner: browserTools, agents: host.activity, passcodeAccess: passcodeAccess
    )
    browsers.remote.withLock { $0 = remote }
    let prepareToQuit: @Sendable () async -> Void = {
        // Disconnects paired devices and stops advertising.
        remote.stop()
        await LiveServices.stopChildren {
            // The fleet's device sessions end and are cleaned up alongside the rest: that can take
            // longer than quitting waits, and must not hold up taking simulators off the proxy.
            async let fleetStopped: Void = fleet.stop(quitting: true)
            await host.stopCaptures()
            // Simulators an agent made as temporary go with the app, by id. Quitting waits only a few
            // seconds for this; what it misses stays on the record and goes at the next launch.
            await TemporarySimulatorRecord.standard.deleteOwn(using: registry)
            // Settings ▸ General ▸ Shut Down Simulators When Tether Quits.
            if Preferences.stopsSimulatorsOnQuit() {
                let running = await registry.refresh().filter { $0.kind == .simulator && $0.isBooted }
                let stopped = await withTaskGroup(of: String?.self) { group in
                    for device in running {
                        group.addTask { await (try? registry.shutdown(device.id)).map { device.id.rawValue } }
                    }
                    return await group.reduce(into: [String]()) { ids, id in ids += id.map { [$0] } ?? [] }
                }
                await fleet.stoppedAtQuit(stopped)
            }
            await fleetStopped
        }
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
        keypadPasscodes: keypadPasscodes,
        handoffNotifications: notifications,
        attention: SystemUserAttention(),
        recording: host.recording,
        buildService: XcodeBuildService(derivedDataFolder: builds),
        buildSettings: UserDefaultsBuildSettingsStore(),
        buildHistory: LiveBuildHistoryService(storeURL: buildHistoryStore, buildsFolder: builds),
        appActions: UserDefaultsAppActionsStore(),
        accessibility: LiveAccessibilityService(server: server),
        reportSummarizer: CrashReportSummarizer(),
        networkCapture: host.network,
        lookin: host.lookin,
        remoteControl: remote,
        fleet: .live(
            host: fleet, backends: backends.filter { $0 is SimulatorBackend || $0 is AndroidBackend },
            registry: registry, server: server, adbServer: adbServer
        ),
        agentConnections: LiveAgentConnectionService.live(),
        prepareToQuit: prepareToQuit,
        allowsAutomaticClipboard: true,
        clipboard: clipboard,
        deviceControl: DeviceControlServices(consent: consent, teams: XcodeAccountTeams(), service: control),
        startingRunners: { physical.startingRunners() },
        loginItems: SystemLoginItemService(),
        buildCacheFolder: builds,
        simulatorPairs: SimulatorPairs.live,
        webInspector: host.webInspector,
        // The View Inspector's Relaunch to Inspect: Tether's view probe, inserted only then.
        viewProbe: ViewProbeClient(),
        windowControl: window,
        appControl: appControl,
        runGoal: server
    )
}

/// - Parameter adbServer: gets true when the program on adb's port is no adb server, and false
///   once one answers there again.
func liveBackends(
    physical: PhysicalDeviceBackend,
    adbServer: Broadcaster<Bool> = Broadcaster(delivery: .latestOnly, replaysLatest: true)
) -> [any DeviceBackend] {
    // A slim boot that a crashed Tether left half done would make the next boot slim too.
    SimulatorSlimBoot.recoverInterruptedBoots()
    // Android emulators and real Android devices (USB / Wireless Debugging), when this Mac has the
    // Android SDK / platform-tools. Without them the backends list nothing; the sidebar does not
    // ask anyone to install them (`BackendStatus.isQuietWhenUnavailable`), and the reason goes to
    // the log once.
    let android = AndroidBackend()
    let androidPhysical = AndroidPhysicalBackend(
        serverRefused: {
            Logger(subsystem: Tether.identity.loggerSubsystem, category: "Android")
                .warning("The program on adb's port does not answer like an adb server. Real Android devices are not listed.")
            adbServer.send(true)
        },
        serverAccepted: { adbServer.send(false) }
    )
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

    /// Stops what the app started for real iPhones and iPads and would outlive it (the watch on a
    /// foldable's displays, the test runner's `xcodebuild`) while `steps`, the rest of quitting,
    /// runs. A child can take seconds to stop, and must not hold up taking simulators off the
    /// proxy; none of the steps needs a command on a real device. `grace` is how long a child has to
    /// stop when asked before it is forced to.
    static func stopChildren(
        _ children: ChildProcesses = .shared, grace: Duration = .seconds(2), while steps: @Sendable () async -> Void
    ) async {
        async let stopped: Void = children.stopAll(grace: grace)
        await steps()
        await stopped
    }

    /// The recorder's options from the Capture settings, read when each recording starts.
    @Sendable static func recordingOptions(defaults: UserDefaults = .standard) -> RecordingOptions {
        let format = Preferences.recordingFormat(in: defaults)
        return RecordingOptions(
            container: format,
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

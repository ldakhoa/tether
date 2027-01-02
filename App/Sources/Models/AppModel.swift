import AppKit
import Foundation
import Observation
import SwiftUI
import TetherCore
import TetherCoreTesting

/// The Inspector's tabs, in the order the title bar shows them.
enum InspectorTab: String, CaseIterable, Identifiable {
    case settings
    case info
    case apps
    case reports
    case network
    case build
    case actions
    case accessibility
    case agent
    case review

    var id: String { rawValue }

    var title: String {
        switch self {
        case .settings: "Device Settings"
        case .info: "Info"
        case .apps: "Apps"
        case .reports: "Reports"
        case .network: "Network"
        case .build: "Build & Run"
        case .actions: "App Actions"
        case .accessibility: "Accessibility"
        case .agent: "Agent"
        case .review: "Review"
        }
    }

    var systemImage: String {
        switch self {
        case .settings: "slider.horizontal.3"
        case .info: "info"
        case .apps: "square.grid.2x2"
        case .reports: "text.document"
        case .network: "network"
        case .build: "hammer"
        case .actions: "bolt"
        case .accessibility: "accessibility"
        case .agent: "sparkle"
        case .review: "pencil.and.outline"
        }
    }
}

enum WindowID {
    static let main = "main"
    /// A window of its own for one device; its value is the `DeviceID`.
    static let device = "device"
}

/// Root of the UI state. Owns the long-lived subscriptions to the registry, the agent server and
/// the recording service.
@MainActor
@Observable
final class AppModel {
    let environment: AppEnvironment
    let devices: DeviceListModel
    /// The main window's device canvas: several devices side by side.
    let deviceCanvas: DeviceCanvasModel
    let activity: ActivityLog
    let server: ServerModel
    /// Remote control from paired iPhones and iPads (Settings ▸ Remote).
    let remote: RemoteModel
    /// Whether Tether shows an item in the menu bar.
    let menuBar: MenuBarSetting
    /// Settings ▸ Agents ▸ Connect an Agent.
    let agentClients: AgentClientsModel
    /// Settings ▸ Agents ▸ Goals: the `run_goal` switch and each agent's program.
    let runGoal: RunGoalModel
    /// Settings ▸ Agents ▸ Command-Line Tool and Agent Skill.
    let commandLine: CommandLineToolModel
    /// Mac notifications for requests the person cannot see.
    let handoffNotifier: HandoffNotifier
    /// Settings ▸ Agents ▸ Alert Me When a Device Needs Me: watches devices agents work on.
    let promptMonitor: DevicePromptMonitor
    /// Settings ▸ Automation and the passcode in the banner.
    let automation: AutomationSettings
    /// The Dock bounce and the sound for an approval or a handoff request that arrives while
    /// Tether is in the background.
    let attention: AttentionRequester
    /// The Settings pane another window asked to show.
    let settingsRequest = SettingsPaneRequest()
    /// Settings ▸ General ▸ Open at Login.
    let loginItem: LoginItemModel
    /// Settings ▸ Advanced ▸ Build Cache.
    let buildCache: BuildCacheModel
    /// Present only when the app runs on the fake agent server.
    let demoAgent: DemoAgent?
    /// Bumped by Find (⌘F) to put the cursor in the sidebar's filter field.
    private(set) var filterFocusRequest = 0
    /// Help ▸ Export Diagnostics…: the sheet the main window shows while this is set.
    var diagnosticsExport: DiagnosticsExportModel?
    /// Set Up Control…: the sheet the main window shows while this is set.
    var deviceControlSetup: DeviceControlSetupModel?
    /// The real devices the person set up for control.
    private(set) var controlledDevices: Set<DeviceID> = []

    /// One mirror per booted device, shared by every window that shows it.
    private(set) var mirrors: [DeviceID: MirrorModel] = [:]
    @ObservationIgnored private let stoppedMirrors: StoppedMirrors
    @ObservationIgnored private var recordings: [DeviceID: Recording] = [:]
    @ObservationIgnored private var tasks: [Task<Void, Never>] = []
    @ObservationIgnored private var approvalPanel: ApprovalPanelController?
    /// Quits the app when `tether app quit` asks. Not in the test host.
    @ObservationIgnored private var quitListener: QuitRequestListener?

    init(environment: AppEnvironment) {
        self.environment = environment
        devices = DeviceListModel(registry: environment.registry)
        activity = ActivityLog()
        server = ServerModel(server: environment.agentServer, address: environment.serverAddress)
        // The demo and the test host remember neither switch.
        let options = LaunchOptions.current
        let store: UserDefaults? = options.usesDemo ? nil : .standard
        stoppedMirrors = StoppedMirrors(store: store)
        // `-DemoRemote` turns the fake on; it never starts the real server.
        let fleet = environment.fleet.map {
            FleetModel(
                hosting: $0, secrets: environment.secretStorage.fleetStore(),
                preferences: environment.secretStorage == .keychain ? store : nil
            )
        }
        remote = RemoteModel(
            service: environment.remoteControl, store: store, enabled: options.usesDemo && options.layout.remoteDemo != nil,
            fleet: fleet
        )
        // The demo's Agent tab opens on an agent's test of Lakeside a few minutes ago.
        if options.usesDemo, DemoContent.showsLakeside(options: options) {
            for call in LakesideContent.agentActivity() {
                activity.apply(call, receivedAt: call.finishedAt ?? call.startedAt)
            }
        }
        menuBar = MenuBarSetting(store: store, shown: options.layout.showsMenuBar ?? false)
        deviceCanvas = DeviceCanvasModel(
            devices: devices, store: store,
            showsAtLaunch: options.usesDemo && DemoContent.wantsCanvas(options: options)
        )
        let helper = AgentSetup.executableURL(inAppBundle: Bundle.main.bundleURL)
        // The demo starts from a fixed mix of states, so its screenshots never depend on this Mac.
        agentClients = AgentClientsModel(
            service: environment.agentConnections,
            executableURL: helper,
            store: store,
            connections: options.usesDemo && !options.isTestHost
                ? AgentClientsModel.demoConnections(helperPath: helper.path(percentEncoded: false))
                : [:],
            server: environment.agentServer
        )
        runGoal = RunGoalModel(
            control: environment.runGoal ?? DemoRunGoalControl(), store: store, canChange: environment.runGoal != nil
        )
        commandLine = CommandLineToolModel.live { text in
            NSPasteboard.general.clearContents()
            NSPasteboard.general.setString(text, forType: .string)
        }
        demoAgent = (environment.agentServer as? FakeAgentServer).map {
            DemoAgent(
                server: $0,
                registry: environment.registry,
                approvals: environment.approvals,
                recorder: environment.recording,
                reviews: environment.reviewCenter
            )
        }
        handoffNotifier = HandoffNotifier(center: environment.handoffNotifications)
        attention = AttentionRequester(attention: environment.attention, defaults: store ?? .standard)
        promptMonitor = DevicePromptMonitor(
            center: environment.handoffs,
            store: store,
            isLocked: DevicePromptMonitor.liveLock(registry: environment.registry),
            source: DevicePromptMonitor.liveSource(registry: environment.registry)
        )
        automation = AutomationSettings(
            automation: environment.automation, handoffs: environment.handoffs, store: store,
            keepsPasscodesUntilQuit: environment.secretStorage.keepsPasscodesUntilQuit,
            keypad: environment.keypadPasscodes
        )
        promptMonitor.automation = environment.automation
        // Remote control's clients are sent the devices as the sidebar's Recent order lists them.
        remote.setDeviceOrder { [weak devices] list in
            await devices?.inRecentOrder(list) ?? list
        }
        loginItem = LoginItemModel(service: environment.loginItems)
        buildCache = BuildCacheModel(folder: environment.buildCacheFolder)
        connectHandoffs()
        connectReviews()
        devices.onDeviceDeleted = { [weak self] id in
            self?.environment.agentServer.retireDeviceRefs(id)
            self?.reviews.discardSessions(of: [id])
        }
        devices.onDevicesVanished = { [weak self] ids in
            for id in ids { self?.environment.agentServer.retireDeviceRefs(id) }
            self?.reviews.discardSessions(of: ids)
        }
        connectDeviceControl()
        environment.windowControl?.model = self
        environment.appControl?.model = self
    }

    isolated deinit {
        for task in tasks { task.cancel() }
    }

    var approvals: ApprovalCenter { environment.approvals }
    var handoffs: HandoffCenter { environment.handoffs }
    var reviews: ReviewCenter { environment.reviewCenter }

    func start() {
        guard tasks.isEmpty else { return }
        let registry = environment.registry
        let deviceUpdates = registry.deviceUpdates()
        let activityUpdates = environment.agentServer.activity()

        tasks.append(Task { [weak self] in
            await registry.start()
            await self?.devices.refreshAvailability()
            await self?.devices.loadCatalogs()
            for await list in deviceUpdates {
                guard let self else { return }
                let previousList = self.devices.devices
                let previousSelection = self.devices.selection
                self.devices.apply(list)
                self.deviceCanvas.devicesChanged(from: previousList, to: self.devices.devices, previousSelection: previousSelection)
                self.syncMirrors(with: list)
                if let setup = self.deviceControlSetup, let device = list.first(where: { $0.id == setup.device.id }) {
                    setup.update(device)
                }
                self.promptMonitor.devicesChanged(booted: Set(list.filter(\.isBooted).map(\.id)))
                // Open Web Views and View Inspector windows say when their simulator starts or
                // shuts down.
                for device in list {
                    self.environment.webInspector?.deviceChanged(device)
                    self.environment.viewInspector?.deviceChanged(device)
                }
                if list.isEmpty { await self.devices.refreshAvailability() }
            }
        })
        tasks.append(Task { [weak self] in
            for await event in activityUpdates {
                self?.activity.apply(event)
                self?.promptMonitor.agentActivity(event)
            }
        })
        if let updates = environment.startingRunners?() {
            tasks.append(Task { [weak self] in
                for await devices in updates { self?.promptMonitor.runnersStarting(on: devices) }
            })
        }
        if let recorder = environment.recording {
            let updates = recorder.recordingUpdates()
            tasks.append(Task { [weak self] in
                for await list in updates {
                    self?.syncRecordings(list)
                }
            })
        }

        let panel = ApprovalPanelController(center: approvals) { [weak self] id in
            self?.devices.device(id)?.name
        }
        approvalPanel = panel
        approvals.onCurrentChange = { [weak panel] request in panel?.present(request) }
        server.start()
        remote.start()
        reviews.start()
        if !LaunchOptions.current.isTestHost { quitListener = QuitRequestListener() }
    }

    // MARK: Mirrors

    var selectedDevice: DeviceDescriptor? { devices.selectedDevice }

    /// The mirror of a booted device.
    func existingMirror(for id: DeviceID) -> MirrorModel? {
        mirrors[id]
    }

    /// Unpair… and `unpair_device`: stops the device's mirror, then has this Mac stop trusting it
    /// (the registry closes the session before devicectl is called). Throws the reason when the
    /// device cannot be unpaired, or when devicectl fails.
    func unpairDevice(_ id: DeviceID) async throws {
        if let device = devices.device(id), let refusal = device.unpairRefusal {
            throw DeviceError.operationFailed(refusal)
        }
        existingMirror(for: id)?.stopMirroring(remembered: false)
        try await devices.unpairDevice(id)
        // The device is not running any more; its mirror goes with it.
        syncMirrors(with: devices.devices)
    }

    /// Unpair… from the sidebar: the error, if any, reaches the person in the usual alert.
    func unpair(_ id: DeviceID) {
        Task {
            do {
                try await unpairDevice(id)
            } catch {
                devices.errorMessage = error.localizedDescription
            }
        }
    }

    /// The title bar's second line for `device`, with the display its mirror shows when the
    /// device has more than one.
    func titleSubtitle(of device: DeviceDescriptor?) -> String {
        guard let device else { return "" }
        return device.titleSubtitle(showing: mirrors[device.id]?.activeDisplayName)
    }

    /// The shared mirror for a booted device. Mirrors are made when a device boots; this makes
    /// one only if a view asks before the device list caught up.
    func mirror(for device: DeviceDescriptor) -> MirrorModel {
        if let existing = mirrors[device.id] { return existing }
        let mirror = makeMirror(for: device)
        mirrors[device.id] = mirror
        return mirror
    }

    /// The status dot for a device.
    func status(of device: DeviceDescriptor) -> DeviceStatus {
        let mirror = mirrors[device.id]
        return DeviceStatus.of(
            device,
            isTransitioning: devices.isTransitioning(device.id),
            mirror: mirror?.phase,
            isShown: mirror?.isShown ?? false
        )
    }

    private func makeMirror(for device: DeviceDescriptor) -> MirrorModel {
        let environment = environment
        let stoppedMirrors = stoppedMirrors
        let mirror = MirrorModel(
            device: device,
            registry: environment.registry,
            recorder: environment.recording,
            copiesScreenshotsToClipboard: { environment.copiesScreenshotsToClipboard() },
            usbMirror: { Preferences.usbMirror() },
            clipboard: environment.clipboard,
            startsStopped: stoppedMirrors.contains(device),
            stoppedDidChange: { stoppedMirrors.set($0, for: device) }
        )
        mirror.recordingDidChange(recordings[device.id])
        return mirror
    }

    /// Switches the open mirrors to what the person now prefers over USB.
    func applyUSBMirrorPreference() {
        for mirror in mirrors.values { mirror.applyUSBMirrorPreference() }
    }

    func syncMirrors(with list: [DeviceDescriptor]) {
        let booted = Dictionary(uniqueKeysWithValues: list.filter(\.isBooted).map { ($0.id, $0) })
        // A mirror is only valid while its device stays booted; the registry closes the session.
        var next = mirrors.filter { booted[$0.key] != nil }
        for (id, device) in booted {
            if let mirror = next[id] {
                mirror.update(device)
            } else {
                next[id] = makeMirror(for: device)
            }
        }
        if Set(next.keys) != Set(mirrors.keys) { mirrors = next }
    }

    private func syncRecordings(_ list: [Recording]) {
        recordings = Dictionary(list.map { ($0.deviceID, $0) }, uniquingKeysWith: { first, _ in first })
        for (id, mirror) in mirrors {
            mirror.recordingDidChange(recordings[id])
        }
    }

    // MARK: Handoffs

    private func connectHandoffs() {
        let notifier = handoffNotifier
        let handoffs = handoffs
        let attention = attention
        // An approval that has to wait for the person calls them too, like a handoff request.
        approvals.onRequestQueued = { [weak attention] _ in attention?.requestArrived() }
        notifier.isAppActive = { NSApp?.isActive ?? false }
        notifier.isShown = { [weak self] id in self?.isShowing(id) ?? false }
        notifier.deviceName = { [weak self] id in self?.devices.device(id)?.name }
        notifier.answer = { [weak handoffs] id, outcome in handoffs?.answer(id, with: outcome) }
        notifier.show = { [weak self] id in self?.showHandoff(on: id) }
        // Settings ▸ Automation: offered when a passcode is saved, since a notification has no
        // secure field.
        notifier.offersAutomation = { [weak self] item in
            guard let self, let id = item.deviceID else { return false }
            return automation.offer(for: item, device: devices.device(id))?.hasSavedPasscode == true
        }
        notifier.letTetherDoIt = { [weak self] id, mode in
            guard let self, let item = handoffs.items.first(where: { $0.id == id }),
                  let device = item.deviceID.flatMap({ devices.device($0) })
            else { return }
            Task { await self.automation.letTetherDoIt(item, device: device, mode: mode) }
        }
        handoffs.onAdd = { [weak notifier, weak attention] item in
            notifier?.requestAdded(item)
            attention?.requestArrived()
        }
        handoffs.onRemove = { [weak notifier] item, _ in notifier?.requestRemoved(item) }
        // The setting asks for notification permission when the person turns it on.
        promptMonitor.onEnable = { [weak notifier] in
            Task { await notifier?.ensurePermission() }
        }
    }

    /// Whether a window shows the device's mirror; for a request without a device, whether the
    /// main window is open.
    func isShowing(_ deviceID: DeviceID?) -> Bool {
        if let deviceID { return mirrors[deviceID]?.isShown ?? false }
        return NSApp?.windows.contains {
            $0.isVisible && $0.identifier?.rawValue.hasPrefix(WindowID.main) == true
        } ?? false
    }

    /// A notification's click: the main window, with the request's device selected.
    func showHandoff(on deviceID: DeviceID?) {
        if let deviceID, devices.device(deviceID) != nil { devices.selection = deviceID }
        LaunchHook.openMainWindow()
        NSApp?.activate()
    }

    private func connectReviews() {
        let attention = attention
        reviews.onRequestArrived = { [weak self, weak attention] request in
            attention?.requestArrived()
            guard let self else { return }
            if self.devices.device(request.deviceID) != nil {
                self.devices.selection = request.deviceID
            }
            if let device = self.devices.device(request.deviceID), device.isBooted {
                let mirror = self.mirror(for: device)
                Task { await self.reviews.startReview(for: mirror, request: request) }
            }
        }
    }

    // MARK: Device control

    /// Whether Set Up Control… applies: a real iPhone or iPad, in an app that can install the
    /// runner.
    func offersControlSetup(for device: DeviceDescriptor) -> Bool {
        environment.deviceControl != nil && device.kind == .physical
            && (device.platform == .iOS || device.platform == .iPadOS)
    }

    /// Whether Tether may install and run its test runner on the device.
    func control(of device: DeviceDescriptor) -> DeviceControlState {
        DeviceControlState.of(device, isSetUp: controlledDevices.contains(device.id))
    }

    /// Shows the Set Up Control sheet for the device (or the device's control, when it is set up).
    func setUpControl(of device: DeviceDescriptor) {
        guard let services = environment.deviceControl, offersControlSetup(for: device) else { return }
        if let current = deviceControlSetup, current.device.id == device.id { return }
        let setup = DeviceControlSetupModel(device: device, service: services.service, teams: services.teams, consent: services.consent)
        setup.consentChanged = { [weak self] in self?.refreshControlledDevices() }
        deviceControlSetup = setup
    }

    private func connectDeviceControl() {
        guard let services = environment.deviceControl else { return }
        refreshControlledDevices()
        if let live = services.service as? LiveDeviceControlService {
            // The setup opens a new session with the driver; the mirror moves to it.
            live.sessionChanged = { [weak self] id in self?.mirrors[id]?.reattach() }
        }
    }

    private func refreshControlledDevices() {
        let ids = environment.deviceControl?.consent.deviceIDs ?? []
        if ids != controlledDevices { controlledDevices = ids }
    }

    // MARK: Windows

    func showMainWindow(_ openWindow: OpenWindowAction) {
        openWindow(id: WindowID.main)
        NSApp.activate()
    }

    /// Gives a booted device a window of its own, or brings its window forward.
    func openDeviceWindow(_ id: DeviceID, _ openWindow: OpenWindowAction) {
        openWindow(id: WindowID.device, value: id)
        NSApp.activate()
    }

    func requestFilterFocus() {
        filterFocusRequest += 1
    }

    /// Shows the Export Diagnostics sheet, unless it is already showing. With `reportingTo`, it is
    /// Report a Bug…: after the person saves, the file is shown in Finder and that page opens.
    func exportDiagnostics(reportingTo issuePage: URL? = nil) {
        guard diagnosticsExport == nil else { return }
        let registry = environment.registry
        let socket = environment.serverAddress
        diagnosticsExport = DiagnosticsExportModel(issuePage: issuePage) {
            await DiagnosticsSetup.live(registry: registry, socketURL: socket)
        }
    }
}

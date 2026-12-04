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
        }
    }

    /// The tab comes from TetherInspector, shows one device's session and needs it running.
    var needsSession: Bool {
        switch self {
        case .settings, .apps, .reports, .network, .build, .actions, .accessibility: true
        case .info, .agent: false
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
    let activity: ActivityLog
    let server: ServerModel
    /// Remote control from paired iPhones and iPads (Settings ▸ Remote).
    let remote: RemoteModel
    /// Whether Tether shows an item in the menu bar.
    let menuBar: MenuBarSetting
    /// Settings ▸ Agents ▸ Connect an Agent.
    let agentClients: AgentClientsModel
    /// Settings ▸ Agents ▸ Command-Line Tool and Agent Skill.
    let commandLine: CommandLineToolModel
    /// The Settings pane another window asked to show.
    let settingsRequest = SettingsPaneRequest()
    /// Present only when the app runs on the fake agent server.
    let demoAgent: DemoAgent?
    /// Bumped by Find (⌘F) to put the cursor in the sidebar's filter field.
    private(set) var filterFocusRequest = 0
    /// Help ▸ Export Diagnostics…: the sheet the main window shows while this is set.
    var diagnosticsExport: DiagnosticsExportModel?

    /// One mirror per booted device, shared by every window that shows it.
    private(set) var mirrors: [DeviceID: MirrorModel] = [:]
    @ObservationIgnored private var recordings: [DeviceID: Recording] = [:]
    @ObservationIgnored private var tasks: [Task<Void, Never>] = []
    @ObservationIgnored private var approvalPanel: ApprovalPanelController?

    init(environment: AppEnvironment) {
        self.environment = environment
        devices = DeviceListModel(registry: environment.registry)
        activity = ActivityLog()
        server = ServerModel(server: environment.agentServer, address: environment.serverAddress)
        // The demo and the test host remember neither switch.
        let options = LaunchOptions.current
        let store: UserDefaults? = options.usesDemo ? nil : .standard
        // `-DemoRemote` turns the fake on; it never starts the real server.
        remote = RemoteModel(service: environment.remoteControl, store: store, enabled: options.usesDemo && options.layout.remoteDemo != nil)
        menuBar = MenuBarSetting(store: store, shown: options.layout.showsMenuBar ?? false)
        let helper = AgentSetup.executableURL(inAppBundle: Bundle.main.bundleURL)
        // The demo starts from a fixed mix of states, so its screenshots never depend on this Mac.
        agentClients = AgentClientsModel(
            service: environment.agentConnections,
            executableURL: helper,
            store: store,
            connections: options.usesDemo && !options.isTestHost
                ? AgentClientsModel.demoConnections(helperPath: helper.path(percentEncoded: false))
                : [:]
        )
        commandLine = CommandLineToolModel.live { text in
            NSPasteboard.general.clearContents()
            NSPasteboard.general.setString(text, forType: .string)
        }
        demoAgent = (environment.agentServer as? FakeAgentServer).map {
            DemoAgent(server: $0, registry: environment.registry, approvals: environment.approvals, recorder: environment.recording)
        }
    }

    isolated deinit {
        for task in tasks { task.cancel() }
    }

    var approvals: ApprovalCenter { environment.approvals }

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
                self.devices.apply(list)
                self.syncMirrors(with: list)
                if list.isEmpty { await self.devices.refreshAvailability() }
            }
        })
        tasks.append(Task { [weak self] in
            for await event in activityUpdates {
                self?.activity.apply(event)
            }
        })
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
    }

    // MARK: Mirrors

    var selectedDevice: DeviceDescriptor? { devices.selectedDevice }

    /// The mirror of a booted device.
    func existingMirror(for id: DeviceID) -> MirrorModel? {
        mirrors[id]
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
        let mirror = MirrorModel(
            device: device,
            registry: environment.registry,
            recorder: environment.recording,
            copiesScreenshotsToClipboard: { environment.copiesScreenshotsToClipboard() }
        )
        mirror.recordingDidChange(recordings[device.id])
        return mirror
    }

    private func syncMirrors(with list: [DeviceDescriptor]) {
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

    /// Shows the Export Diagnostics sheet, unless it is already showing.
    func exportDiagnostics() {
        guard diagnosticsExport == nil else { return }
        let registry = environment.registry
        let socket = environment.serverAddress
        diagnosticsExport = DiagnosticsExportModel {
            await DiagnosticsSetup.live(registry: registry, socketURL: socket)
        }
    }
}

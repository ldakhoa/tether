import AppKit
import SwiftUI
import TetherCore

/// States the app can start in, set with launch arguments, so screenshots and checks can reach
/// them without driving the pointer. They work in the demo and in live mode, and are ignored in
/// the unit-test host.
///
/// - `-DemoSelect <device name>` selects that device as soon as it is listed (and nothing else
///   before it); `-DemoSelect none` selects nothing.
/// - `-DemoOpenDeviceWindow YES` gives the selected device a window of its own.
/// - `-DemoOpenSettings YES` opens Settings.
/// - `-DemoOpenViewInspector YES` opens Inspect Views… for the selected device (the demo's made-up
///   screen), in 3D, with a button selected (Lakeside's "Reserve", or "Open" in the test host's
///   screen); `-DemoViewInspectorSelect <text>`
///   selects the first view whose class or text is `<text>` instead (`none`: nothing), and
///   `-DemoViewInspectorHide sidebar|inspector` starts it with that pane hidden. With
///   `-DemoWindowSize` the window takes that size too. Photograph it with
///   `-DemoSnapshotWindow views`.
/// - `-DemoInspectorTab <settings|info|apps|reports|network|build|actions|accessibility|agent>` picks the inspector
///   tab windows start with.
/// - `-DemoUserDefaults <bundle id>` opens that app's User Defaults sheet in the Apps tab.
/// - `-DemoTargetAppPicker YES` opens the Target App picker in App Actions once the apps load;
///   `-DemoTargetAppSearch <text>` also types a search into it. Photograph it with
///   `-DemoSnapshotWindow popover`.
/// - `-DemoLongContent YES` gives the demo's running devices long reports and about 80 apps
///   (see `DemoContent`).
/// - `-DemoEmulatorSheet edit|duplicate|menu` opens the selected Android emulator's Edit… or
///   Duplicate… sheet, or a sheet picturing its context menu as a column of buttons (a real menu
///   can't be photographed). `-DemoAndroid YES -DemoSelect "Pixel 9"` gives the demo one.
///   Photograph it with `-DemoSnapshotWindow sheet`.
/// - `-DemoNetworkMode proxy` opens the Network tab on the proxy's requests instead of app
///   metrics. `-DemoNetworkMode setup -DemoSelect "Test iPhone"` connects the demo's real iPhone
///   with capture on and its three setup steps still to do.
/// - `-DemoRequest passcode|unlock|turn` shows a request for the person on the selected device: a
///   passcode prompt nobody waits for, a locked device, or an agent's own request. Only a real
///   device or an Android emulator takes a passcode (`-DemoAndroid running -DemoSelect "Pixel 9"`).
///   The demo only.
/// - `-DemoAppearance light|dark` overrides the system appearance (`-AppleInterfaceStyle Light`
///   cannot turn a dark system light).
///
/// None of these activate the app, so a launch with `open -g` stays in the background.
@MainActor
enum DemoLaunchState {
    static let selectKey = "DemoSelect"
    static let openDeviceWindowKey = "DemoOpenDeviceWindow"
    static let openSettingsKey = "DemoOpenSettings"
    static let openViewInspectorKey = "DemoOpenViewInspector"
    static let viewInspectorSelectKey = "DemoViewInspectorSelect"
    static let viewInspectorHideKey = "DemoViewInspectorHide"
    static let inspectorTabKey = "DemoInspectorTab"
    static let appearanceKey = "DemoAppearance"
    static let userDefaultsKey = "DemoUserDefaults"
    static let targetAppPickerKey = "DemoTargetAppPicker"
    static let targetAppSearchKey = "DemoTargetAppSearch"
    static let emulatorSheetKey = "DemoEmulatorSheet"
    static let networkModeKey = "DemoNetworkMode"
    static let requestKey = "DemoRequest"

    private static var hasApplied = false

    /// What `-DemoSelect` asks for, if anything.
    static func launchSelection(from defaults: UserDefaults) -> DeviceListModel.LaunchSelection? {
        guard let name = defaults.string(forKey: selectKey), !name.isEmpty else { return nil }
        return name.lowercased() == "none" ? .nothing : .device(named: name)
    }

    /// The inspector tab `-DemoInspectorTab` names, if any.
    static func initialInspectorTab(options: LaunchOptions = .current, defaults: UserDefaults = .standard) -> InspectorTab? {
        guard !options.isTestHost else { return nil }
        return defaults.string(forKey: inspectorTabKey).flatMap(InspectorTab.init(rawValue:))
    }

    /// The app `-DemoUserDefaults` names, if any.
    static func userDefaultsApp(options: LaunchOptions = .current, defaults: UserDefaults = .standard) -> String? {
        guard !options.isTestHost else { return nil }
        return defaults.string(forKey: userDefaultsKey).flatMap { $0.isEmpty ? nil : $0 }
    }

    /// The search to open the Target App picker with, if `-DemoTargetAppPicker` asks for it.
    static func targetAppPickerQuery(options: LaunchOptions = .current, defaults: UserDefaults = .standard) -> String? {
        guard !options.isTestHost, defaults.bool(forKey: targetAppPickerKey) else { return nil }
        return defaults.string(forKey: targetAppSearchKey) ?? ""
    }

    /// Whether `-DemoNetworkMode` opens the Network tab on the proxy.
    static func networkStartsOnProxy(options: LaunchOptions = .current, defaults: UserDefaults = .standard) -> Bool {
        !options.isTestHost && ["proxy", "setup"].contains(defaults.string(forKey: networkModeKey)?.lowercased())
    }

    /// The appearance `-DemoAppearance` names, if any.
    static func appearanceName(options: LaunchOptions = .current, defaults: UserDefaults = .standard) -> NSAppearance.Name? {
        guard !options.isTestHost else { return nil }
        switch defaults.string(forKey: appearanceKey)?.lowercased() {
        case "light": return .aqua
        case "dark": return .darkAqua
        default: return nil
        }
    }

    /// Sets the selection before the first device list arrives. Call before `AppModel.start()`.
    static func applySelection(to model: AppModel, options: LaunchOptions = .current, defaults: UserDefaults = .standard) {
        guard !options.isTestHost, let choice = launchSelection(from: defaults) else { return }
        model.devices.selectAtLaunch(choice)
    }

    /// Opens the windows the arguments ask for, once the device list has loaded.
    static func openWindows(for model: AppModel, openWindow: OpenWindowAction, openSettings: OpenSettingsAction) async {
        guard !LaunchOptions.current.isTestHost, !hasApplied else { return }
        hasApplied = true
        let defaults = UserDefaults.standard
        let opensDeviceWindow = defaults.bool(forKey: openDeviceWindowKey)
        let opensSettings = defaults.bool(forKey: openSettingsKey)
        let opensViewInspector = defaults.bool(forKey: openViewInspectorKey)
        let emulatorSheet = defaults.string(forKey: emulatorSheetKey)
            .flatMap { EmulatorSheetRequest.Sheet(rawValue: $0.lowercased()) }
        let request = LaunchOptions.current.usesDemo ? defaults.string(forKey: requestKey)?.lowercased() : nil
        guard opensDeviceWindow || opensSettings || opensViewInspector || emulatorSheet != nil || request != nil else { return }

        if opensDeviceWindow {
            // Backends list their devices a moment after launch.
            for _ in 0..<100 where model.selectedDevice == nil {
                try? await Task.sleep(for: .milliseconds(100))
            }
            if let device = model.selectedDevice, device.isBooted {
                openWindow(id: WindowID.device, value: device.id)
            }
        }
        if opensSettings {
            openSettings()
            // `-DemoRemote pairing`: the pairing sheet, over Settings ▸ Remote; `member`: then a
            // hub member's code in place of the sheet's. The demo only.
            if LaunchOptions.current.usesDemo, let demo = LaunchOptions.current.layout.remoteDemo, demo != .on {
                try? await Task.sleep(for: .milliseconds(500))
                model.remote.beginPairing()
                if demo == .member {
                    try? await Task.sleep(for: .milliseconds(500))
                    (model.remote.service as? FakeRemoteControl)?.openMemberPairing()
                }
            }
        }
        if let request {
            await showRequest(request, on: model)
        }
        if opensViewInspector {
            await openViewInspector(for: model, defaults: defaults)
        }
        if let emulatorSheet {
            for _ in 0..<100 where model.selectedDevice == nil {
                try? await Task.sleep(for: .milliseconds(100))
            }
            if let device = model.selectedDevice, model.devices.isManagedEmulator(device) {
                model.devices.emulatorSheetRequest = EmulatorSheetRequest(sheet: emulatorSheet, device: device.id)
            }
        }
    }

    private static func showRequest(_ kind: String, on model: AppModel) async {
        for _ in 0..<100 where model.selectedDevice == nil {
            try? await Task.sleep(for: .milliseconds(100))
        }
        guard let device = model.selectedDevice else { return }
        let client = AgentClient(name: "Claude Code")
        let center = model.handoffs
        switch kind {
        case "passcode":
            let message = "The device shows “Enter Passcode for ‘Lakeside’”."
            let request = HandoffRequest(client: client, deviceID: device.id, reason: .authentication, message: message)
            center.raise(request, title: HandoffTitle.of(request))
        case "unlock":
            let message = "\(device.name) is locked. Unlock it so the agent can go on."
            let request = HandoffRequest(client: client, deviceID: device.id, reason: .deviceLocked, message: message)
            Task { _ = await center.requestUser(request) }
        case "turn":
            let message = "Sign in to Lakeside with the code that was just sent to your phone."
            let request = HandoffRequest(client: client, deviceID: device.id, reason: .agentRequest, message: message)
            Task { _ = await center.requestUser(request) }
        default: break
        }
    }

    /// `-DemoOpenViewInspector`: the selected device's View Inspector, with a view selected once
    /// the snapshot is in.
    private static func openViewInspector(for model: AppModel, defaults: UserDefaults) async {
        for _ in 0..<100 where model.selectedDevice == nil {
            try? await Task.sleep(for: .milliseconds(100))
        }
        guard let device = model.selectedDevice, ViewInspectorUI.canInspect(device),
            let inspector = model.environment.viewInspector
        else { return }
        let views = inspector.showViews(of: device)
        switch defaults.string(forKey: viewInspectorHideKey)?.lowercased() {
        case "sidebar": views.isSidebarPresented = false
        case "inspector": views.isInspectorPresented = false
        default: break
        }
        if let size = LaunchOptions.current.layout.windowSize,
            let window = inspector.windows.openWindows.first(where: { $0.model === views })?.window
        {
            LayoutLaunch.resize(window, to: size)
        }
        for _ in 0..<100 where views.state != .loaded {
            try? await Task.sleep(for: .milliseconds(50))
        }
        let query = defaults.string(forKey: viewInspectorSelectKey) ?? (DemoContent.showsLakeside() ? "Reserve" : "Open")
        if let snapshot = views.snapshot, let node = ViewInspectorUI.firstNode(matching: query, in: snapshot) {
            views.select(node.id)
        }
    }
}

/// `-DemoEmulatorSheet menu`: a device's sidebar context menu drawn as a column of buttons in a
/// sheet, to show which items appear and which are enabled.
struct DemoContextMenuPicture: View {
    let device: DeviceDescriptor

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            DeviceContextMenu(
                device: device, renaming: .constant(nil), newName: .constant(""), deleting: .constant(nil),
                shuttingDown: .constant(nil), unpairing: .constant(nil), wiping: .constant(nil)
            )
        }
        .buttonStyle(.borderless)
        .padding(16)
        .frame(width: 240, alignment: .topLeading)
    }
}

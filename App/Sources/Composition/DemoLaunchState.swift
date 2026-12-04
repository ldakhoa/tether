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
/// - `-DemoInspectorTab <settings|info|apps|reports|network|build|actions|accessibility|agent>` picks the inspector
///   tab windows start with.
/// - `-DemoUserDefaults <bundle id>` opens that app's User Defaults sheet in the Apps tab.
/// - `-DemoTargetAppPicker YES` opens the Target App picker in App Actions once the apps load;
///   `-DemoTargetAppSearch <text>` also types a search into it. Photograph it with
///   `-DemoSnapshotWindow popover`.
/// - `-DemoLongContent YES` gives the demo's running devices long reports and about 80 apps
///   (see `DemoContent`).
/// - `-DemoAppearance light|dark` overrides the system appearance (`-AppleInterfaceStyle Light`
///   cannot turn a dark system light).
///
/// None of these activate the app, so a launch with `open -g` stays in the background.
@MainActor
enum DemoLaunchState {
    static let selectKey = "DemoSelect"
    static let openDeviceWindowKey = "DemoOpenDeviceWindow"
    static let openSettingsKey = "DemoOpenSettings"
    static let inspectorTabKey = "DemoInspectorTab"
    static let appearanceKey = "DemoAppearance"
    static let userDefaultsKey = "DemoUserDefaults"
    static let targetAppPickerKey = "DemoTargetAppPicker"
    static let targetAppSearchKey = "DemoTargetAppSearch"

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
        guard opensDeviceWindow || opensSettings else { return }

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
            // `-DemoRemote pairing`: the pairing sheet, over Settings ▸ Remote. The demo only.
            if LaunchOptions.current.usesDemo, LaunchOptions.current.layout.remoteDemo == .pairing {
                try? await Task.sleep(for: .milliseconds(500))
                model.remote.beginPairing()
            }
        }
    }
}

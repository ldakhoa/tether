import SwiftUI
import TetherCore
import TetherInspector

/// The Device menu's Appearance, Accessibility, Location and Sound submenus, from the key
/// window's device settings. A setting the device cannot change is left out, and a submenu with
/// nothing in it is not shown, so the menu never fills with disabled items.
struct DeviceSettingsMenus: View {
    let settings: DeviceMenuSettings
    var platform: DevicePlatform?
    var showsSimulatorDebug = false

    private var isAndroid: Bool { platform == .android }

    var body: some View {
        let currentPlatform = platform ?? .iOS
        if let state = settings.state {
            if let appearance = state.appearance {
                let title = isAndroid ? "Theme" : "Appearance"
                Menu(title) {
                    Picker(title, selection: binding(appearance) { .appearance($0) }) {
                        Text("Light").tag(Appearance.light)
                        Text("Dark").tag(Appearance.dark)
                    }
                    .pickerStyle(.inline)
                    .labelsHidden()
                }
            }
            if hasAccessibility(state) {
                Menu("Accessibility") {
                    toggle(isAndroid ? "TalkBack" : "VoiceOver", state.voiceOver) { .voiceOver($0) }
                    toggle(isAndroid ? "High Contrast Text" : "Increase Contrast", state.increaseContrast) { .increaseContrast($0) }
                    toggle(isAndroid ? "Remove Animations" : "Reduce Motion", state.reduceMotion) { .reduceMotion($0) }
                    toggle("Reduce Transparency", state.reduceTransparency) { .reduceTransparency($0) }
                    toggle("Show Borders", state.showBorders) { .showBorders($0) }
                    if let filter = state.colorFilter {
                        Picker(isAndroid ? "Color Correction" : "Color Filter", selection: binding(filter) { .colorFilter($0) }) {
                            ForEach(ColorFilter.allCases, id: \.self) { Text($0.title).tag($0) }
                        }
                    }
                    if let size = state.contentSize {
                        Picker(isAndroid ? "Font Size" : "Text Size", selection: binding(size) { .contentSize($0) }) {
                            ForEach(ContentSize.allCases, id: \.self) { Text($0.title(for: currentPlatform)).tag($0) }
                        }
                    }
                }
            }
        }
        if settings.supportsLocation {
            Menu("Location") {
                let current = settings.state?.simulatedLocation
                Toggle("None", isOn: Binding(get: { current == nil }, set: { if $0 { set(nil) } }))
                Divider()
                ForEach(LocationPreset.all) { preset in
                    Toggle(preset.name, isOn: Binding(get: { current == preset.location }, set: { if $0 { set(preset.location) } }))
                }
            }
        }
        if !showsSimulatorDebug, let slow = settings.state?.slowAnimations {
            Toggle("Slow Animations", isOn: Binding(get: { slow }, set: { apply(.slowAnimations($0)) }))
        }
        if let volume = settings.state?.volume {
            Menu(isAndroid ? "Media Volume" : "Sound") {
                let level = DeviceMenuSettings.nearestVolumeLevel(to: volume)
                ForEach(DeviceMenuSettings.volumeLevels, id: \.self) { value in
                    Toggle(value == 0 ? "Mute" : "Volume \(Int(value * 100))%", isOn: Binding(
                        get: { level == value },
                        set: { if $0 { apply(.volume(value)) } }
                    ))
                }
            }
        }
    }

    private func hasAccessibility(_ state: DeviceSettingsState) -> Bool {
        [state.voiceOver, state.increaseContrast, state.reduceMotion, state.reduceTransparency, state.showBorders]
            .contains { $0 != nil } || state.colorFilter != nil || state.contentSize != nil
    }

    @ViewBuilder
    private func toggle(_ title: String, _ value: Bool?, _ setting: @escaping (Bool) -> DeviceSetting) -> some View {
        if let value {
            Toggle(title, isOn: Binding(get: { value }, set: { apply(setting($0)) }))
        }
    }

    private func binding<Value>(_ value: Value, _ setting: @escaping (Value) -> DeviceSetting) -> Binding<Value> {
        Binding(get: { value }, set: { apply(setting($0)) })
    }

    private func apply(_ setting: DeviceSetting) {
        Task { await settings.apply(setting) }
    }

    private func set(_ location: GeoLocation?) {
        Task { await settings.setLocation(location) }
    }
}

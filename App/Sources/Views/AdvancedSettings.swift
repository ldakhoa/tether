import SwiftUI
import TetherTheme

/// Settings ▸ Advanced: the build cache, diagnostics and the warnings the person turned off.
struct AdvancedSettingsPane: View {
    @Environment(AppModel.self) private var model
    @Environment(\.openWindow) private var openWindow
    /// Bumped by Reset Warnings, to read the preferences again.
    @State private var warningsVersion = 0
    @State private var confirmsClear = false
    private let defaults: UserDefaults

    init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
    }

    var body: some View {
        let cache = model.buildCache
        Form {
            Section {
                LabeledContent {
                    Text(cache.sizeText)
                        .foregroundStyle(.theme.secondaryText)
                        .monospacedDigit()
                } label: {
                    Text(SettingsItem.buildCache.title)
                    Text(SettingsItem.buildCache.detail)
                }
                LabeledContent("Location") {
                    PathText(path: (cache.folder.path(percentEncoded: false) as NSString).abbreviatingWithTildeInPath)
                }
                HStack {
                    if let error = cache.errorMessage {
                        Label(error, systemImage: "exclamationmark.triangle")
                            .font(.caption)
                            .foregroundStyle(.theme.error)
                    }
                    Spacer()
                    Button("Show in Finder") { cache.showInFinder() }
                    Button("Clear Build Cache…") { confirmsClear = true }
                        .disabled(cache.isClearing || cache.size == 0)
                }
            } header: {
                Text("Build & Run")
            }
            Section("Troubleshooting") {
                LabeledContent {
                    Button("Export Diagnostics…") {
                        model.showMainWindow(openWindow)
                        model.exportDiagnostics()
                    }
                    .fixedSize()
                } label: {
                    ItemLabel(.exportDiagnostics)
                }
                LabeledContent {
                    Button(SettingsItem.resetWarnings.title) {
                        Preferences.resetWarnings(in: defaults)
                        warningsVersion += 1
                    }
                    .fixedSize()
                    .disabled(!hasSuppressedWarnings)
                } label: {
                    Text("Warnings")
                    Text(SettingsItem.resetWarnings.detail)
                }
            }
        }
        .formStyle(.grouped)
        .task { await cache.refresh() }
        .confirmationDialog("Clear the build cache?", isPresented: $confirmsClear) {
            Button("Clear Build Cache", role: .destructive) {
                Task { await cache.clear() }
            }
        } message: {
            Text("Tether removes what Build & Run built for every project. The next build of each project starts from scratch and takes longer.")
        }
    }

    private var hasSuppressedWarnings: Bool {
        _ = warningsVersion
        return Preferences.hasSuppressedWarnings(in: defaults)
    }
}

/// Settings ▸ General ▸ Open at Login: the switch, and a row when macOS waits for the person to
/// allow it in System Settings.
struct LoginItemSection: View {
    let loginItem: LoginItemModel
    /// False in snapshots, which show a given state.
    var refreshesOnAppear = true

    var body: some View {
        Section {
            Toggle(isOn: Binding(get: { loginItem.isOn }, set: { loginItem.setOn($0) })) {
                ItemLabel(.openAtLogin)
            }
            .tint(ThemeStyle(.accent))
            if loginItem.needsApproval {
                LabeledContent {
                    Button("Open Login Items Settings…") { loginItem.openSystemSettings() }
                        .fixedSize()
                } label: {
                    Label {
                        Text("Needs Your Approval")
                        Text("Allow Tether in System Settings ▸ General ▸ Login Items to open it at login.")
                    } icon: {
                        Image(systemName: "exclamationmark.triangle.fill")
                            .foregroundStyle(.yellow)
                    }
                }
            }
            if let error = loginItem.errorMessage {
                Label(error, systemImage: "exclamationmark.triangle")
                    .font(.caption)
                    .foregroundStyle(.theme.error)
            }
        } header: {
            Text("Login")
        }
        // Read again each time the pane shows: the person may have changed it in System Settings.
        .onAppear { if refreshesOnAppear { loginItem.refresh() } }
    }
}

/// Settings ▸ Simulators ▸ Removed Devices: what Remove from List hid, with Restore.
struct RemovedDevicesSection: View {
    let devices: DeviceListModel

    var body: some View {
        Section {
            let hidden = devices.hiddenDevices
            if hidden.isEmpty {
                Text("No Removed Devices")
                    .foregroundStyle(.theme.secondaryText)
            }
            ForEach(hidden) { device in
                LabeledContent {
                    Button("Restore") { devices.restore(device.id) }
                        .fixedSize()
                } label: {
                    Label {
                        Text(device.name)
                        Text("\(device.platform.displayName) \(device.osVersion) · \(DeviceGroup(kind: device.kind).singularTitle)")
                    } icon: {
                        Image(systemName: device.platform.symbolName)
                            .foregroundStyle(.theme.secondaryText)
                    }
                }
            }
        } header: {
            Text(SettingsItem.removedDevices.title)
        } footer: {
            Text("Removed devices stay on this Mac, and agents still see and use them. One that is running shows in the sidebar until it shuts down.")
                .font(.caption)
                .foregroundStyle(.theme.secondaryText)
        }
    }
}

import SwiftUI
import TetherCore
import TetherTheme

/// Tether ▸ Check for Updates…, after About Tether. Disabled, with a tooltip saying why, when
/// this build or launch does not update.
struct UpdateCommands: Commands {
    let updates: UpdatesModel

    var body: some Commands {
        CommandGroup(after: .appInfo) {
            CheckForUpdatesButton(updates: updates)
        }
    }
}

struct CheckForUpdatesButton: View {
    let updates: UpdatesModel

    var body: some View {
        Button(SettingsItem.checkForUpdates.title + "…") { updates.checkForUpdates() }
            .disabled(!updates.canCheck)
            .help(updates.unavailableReason ?? "")
    }
}

/// Settings ▸ General ▸ Updates: the two switches, when Tether last checked, and Check Now.
/// When the updater does not run, the switches are disabled and a line says why.
struct UpdatesSection: View {
    let updates: UpdatesModel
    /// False in snapshots, which show a given state.
    var refreshesOnAppear = true
    var identity = Tether.identity

    var body: some View {
        Section {
            if identity.isRelease || identity.isNightly {
                LabeledContent("Update Channel", value: identity.isNightly ? "Nightly" : "Stable")
            }
            Toggle(isOn: Binding(get: { updates.checksAutomatically }, set: { updates.setChecksAutomatically($0) })) {
                ItemLabel(.checkForUpdatesAutomatically)
            }
            .disabled(!updates.canChangeSettings)
            Toggle(isOn: Binding(get: { updates.downloadsAutomatically }, set: { updates.setDownloadsAutomatically($0) })) {
                ItemLabel(.downloadUpdatesAutomatically)
            }
            .disabled(!updates.canChangeSettings || !updates.checksAutomatically)
            LabeledContent {
                Button("Check Now") { updates.checkForUpdates() }
                    .disabled(!updates.canCheck)
                    .fixedSize()
            } label: {
                Text(SettingsItem.checkForUpdates.title)
                Text(updates.isRunning ? updates.lastCheckText : SettingsItem.checkForUpdates.detail)
            }
            if let reason = updates.unavailableReason {
                Label(reason, systemImage: "info.circle")
                    .font(.caption)
                    .foregroundStyle(.theme.secondaryText)
            }
        } header: {
            Text("Updates")
        }
        .tint(ThemeStyle(.accent))
        .onAppear { if refreshesOnAppear { updates.refresh() } }
    }
}

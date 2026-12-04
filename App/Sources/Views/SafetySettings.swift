import SwiftUI
import TetherCore
import TetherTheme

/// Settings ▸ Agents ▸ Safety: the switch for questions about risky actions, and the agents and
/// actions the person allowed "Always".
struct SafetySettingsSection: View {
    let policy: ApprovalPolicy
    @State private var confirmsTurningOff = false

    var body: some View {
        Section {
            Toggle(isOn: Binding(
                get: { policy.asksBeforeRiskyActions },
                set: { asks in
                    // Turning it off says what it means first; turning it on needs no question.
                    if asks { policy.setAsksBeforeRiskyActions(true) } else { confirmsTurningOff = true }
                }
            )) {
                ItemLabel(.askBeforeRiskyActions)
            }
            .tint(ThemeStyle(.accent))
            .confirmationDialog(
                "Turn Off Questions for Risky Actions?",
                isPresented: $confirmsTurningOff,
                titleVisibility: .visible
            ) {
                Button("Turn Off", role: .destructive) { policy.setAsksBeforeRiskyActions(false) }
                Button("Cancel", role: .cancel) {}
            } message: {
                Text(Self.turnOffMessage)
            }
            if !policy.asksBeforeRiskyActions {
                LabeledContent {
                    Button("Turn On") { policy.setAsksBeforeRiskyActions(true) }
                        .fixedSize()
                } label: {
                    Label {
                        Text("Agents Are Not Asking")
                        Text(Self.warning)
                    } icon: {
                        Image(systemName: "exclamationmark.triangle.fill")
                            .foregroundStyle(.orange)
                    }
                }
            }
            LabeledContent {
                Button("Reset") { policy.reset() }
                    .disabled(policy.alwaysAllowed.isEmpty)
                    .fixedSize()
            } label: {
                ItemLabel(.alwaysAllowedActions)
            }
            if policy.alwaysAllowed.isEmpty {
                Text("Nothing is always allowed.")
                    .foregroundStyle(.theme.secondaryText)
            }
            ForEach(policy.alwaysAllowed) { entry in
                LabeledContent {
                    Button {
                        policy.remove(entry)
                    } label: {
                        Image(systemName: "minus.circle")
                            .frame(width: 18, height: 18)
                            .contentShape(.rect)
                    }
                    .buttonStyle(.borderless)
                    .foregroundStyle(.theme.secondaryText)
                    .help("Ask again before \(entry.client) does this")
                    .accessibilityLabel("Remove \(entry.title)")
                } label: {
                    Text(entry.title)
                }
            }
        } header: {
            Text("Safety")
        }
        .id(SettingsItem.askBeforeRiskyActions)
    }

    static let turnOffMessage =
        "Agents will install apps, open links, build and run projects and the like on your devices without asking you first. "
        + "Uninstalling an app, resetting the keychain and deleting a simulator still ask every time."

    static let warning = "Installing, opening links, building and the like run at once. Actions that erase data still ask."
}

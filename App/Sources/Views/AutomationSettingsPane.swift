import SwiftUI
import TetherCore
import TetherTheme

/// Settings ▸ Automation: whether Tether unlocks devices and enters their passcodes for agents,
/// and the passcodes it may enter.
struct AutomationSettingsPane: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        AutomationSettingsForm(settings: model.automation, devices: model.devices.devices)
    }
}

/// The pane's form, apart from the app model for snapshots.
struct AutomationSettingsForm: View {
    let settings: AutomationSettings
    /// The devices to offer in Add…; the ones Tether cannot unlock are left out.
    let devices: [DeviceDescriptor]
    @State private var adding = false

    var body: some View {
        Form {
            Section {
                Picker(selection: Binding(get: { settings.mode }, set: { settings.setMode($0) })) {
                    ForEach(AutomationMode.allCases) { mode in
                        Text(mode.title).tag(mode)
                    }
                } label: {
                    ItemLabel(.automationMode)
                }
                .pickerStyle(.radioGroup)
            } header: {
                Text("Automation")
            } footer: {
                Text(AutomationSettings.footer)
                    .font(.caption)
                    .foregroundStyle(.theme.secondaryText)
            }
            .id(SettingsItem.automationMode)

            Section {
                LabeledContent {
                    Button("Add…") { adding = true }
                        .fixedSize()
                } label: {
                    ItemLabel(settings.savedPasscodesItem)
                }
                if let error = settings.storeError {
                    Label(error, systemImage: "exclamationmark.triangle")
                        .foregroundStyle(.theme.secondaryText)
                }
                if settings.saved.isEmpty {
                    Text("No passcodes are saved. Tether asks you to unlock a device.")
                        .foregroundStyle(.theme.secondaryText)
                }
                ForEach(settings.saved) { entry in
                    LabeledContent {
                        Button {
                            settings.remove(entry.deviceID)
                        } label: {
                            Image(systemName: "minus.circle")
                                .frame(width: 18, height: 18)
                                .contentShape(.rect)
                        }
                        .buttonStyle(.borderless)
                        .foregroundStyle(.theme.secondaryText)
                        .help("Forget the passcode for \(entry.deviceName)")
                        .accessibilityLabel("Remove the passcode for \(entry.deviceName)")
                    } label: {
                        Label(entry.deviceName, systemImage: "key")
                    }
                }
            }
            .id(SettingsItem.savedPasscodes)
        }
        .formStyle(.grouped)
        .sheet(isPresented: $adding) {
            AddPasscodeSheet(settings: settings, devices: devices.filter(AutomationSettings.supports))
        }
    }
}

/// Settings ▸ Automation ▸ Add…: a device and its passcode.
struct AddPasscodeSheet: View {
    let settings: AutomationSettings
    let devices: [DeviceDescriptor]
    @Environment(\.dismiss) private var dismiss
    @State private var deviceID: DeviceID?
    @State private var passcode = ""
    @State private var failed = false

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            Text("Save a Device Passcode")
                .font(.headline)
            Text("Tether enters it on the device’s lock screen or passcode prompt when Automation allows. \(settings.whereSaved), and agents never see it.")
                .font(.callout)
                .foregroundStyle(.theme.secondaryText)
                .fixedSize(horizontal: false, vertical: true)
            Form {
                Picker("Device", selection: $deviceID) {
                    if devices.isEmpty {
                        Text("No Android emulators or iPhones").tag(DeviceID?.none)
                    }
                    ForEach(devices) { device in
                        Text(device.name).tag(Optional(device.id))
                    }
                }
                SecureField("Passcode", text: $passcode)
                    .onSubmit(save)
            }
            if failed, let error = settings.storeError {
                Text(error)
                    .font(.caption)
                    .foregroundStyle(.theme.warning)
            }
            HStack {
                Spacer()
                Button("Cancel", role: .cancel) { dismiss() }
                    .keyboardShortcut(.cancelAction)
                Button("Save", action: save)
                    .keyboardShortcut(.defaultAction)
                    .buttonStyle(.themeProminent)
                    .disabled(selected == nil || passcode.isEmpty)
            }
        }
        .padding(20)
        .frame(width: 420)
        .onAppear { deviceID = deviceID ?? devices.first?.id }
    }

    private var selected: DeviceDescriptor? {
        devices.first { $0.id == deviceID }
    }

    private func save() {
        guard let selected, !passcode.isEmpty else { return }
        if settings.save(passcode, for: selected) {
            passcode = ""
            dismiss()
        } else {
            failed = true
        }
    }
}

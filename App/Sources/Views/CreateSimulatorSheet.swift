import SwiftUI
import TetherTheme
import TetherCore

/// Creates a simulator from a device type and an OS version.
struct CreateSimulatorSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var form: CreateSimulatorForm
    @State private var error: String?
    @State private var isCreating = false

    init(catalogs: [BackendCatalog], platform: DevicePlatform? = nil) {
        _form = State(initialValue: CreateSimulatorForm(catalogs: catalogs, platform: platform))
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Text("New Simulator")
                .font(.headline)
                .padding([.horizontal, .top], 20)
            Form {
                Picker("Device Type", selection: Binding(get: { form.choiceID }, set: { if let id = $0 { form.select(id) } })) {
                    ForEach(form.catalogs) { catalog in
                        let choices = form.choices.filter { $0.backendID == catalog.backendID }
                        if form.catalogs.count > 1 {
                            Section(catalog.displayName) { options(choices) }
                        } else {
                            options(choices)
                        }
                    }
                }
                Picker("OS Version", selection: $form.runtimeID) {
                    ForEach(form.runtimes) { runtime in
                        Text(runtime.name).tag(Optional(runtime.id))
                    }
                }
                .disabled(form.runtimes.isEmpty)
                TextField("Name", text: Binding(get: { form.name }, set: { form.setName($0) }))
                if form.selectedChoice != nil && form.runtimes.isEmpty {
                    Text("No installed OS can run this device type.")
                        .font(.callout)
                        .foregroundStyle(.theme.secondaryText)
                }
                if let error {
                    Label(error, systemImage: "exclamationmark.triangle.fill")
                        .foregroundStyle(.theme.error)
                }
            }
            .formStyle(.grouped)
            .scrollDisabled(true)
            HStack {
                Spacer()
                if isCreating { ProgressView().controlSize(.small) }
                Button("Cancel", role: .cancel) { dismiss() }
                    .keyboardShortcut(.cancelAction)
                Button("Create") { create() }
                    .keyboardShortcut(.defaultAction)
                    .tint(ThemeStyle(.accent))
                    .disabled(!form.canCreate || isCreating)
            }
            .padding([.horizontal, .bottom], 20)
        }
        .frame(width: 440)
        .fixedSize(horizontal: false, vertical: true)
    }

    private func options(_ choices: [CreateSimulatorForm.Choice]) -> some View {
        ForEach(choices) { choice in
            Text(choice.template.name).tag(Optional(choice.id))
        }
    }

    private func create() {
        guard let choice = form.selectedChoice, let runtimeID = form.runtimeID else { return }
        isCreating = true
        error = nil
        Task {
            error = await model.devices.createDevice(
                backendID: choice.backendID, name: form.trimmedName, templateID: choice.template.id, runtimeID: runtimeID)
            isCreating = false
            if error == nil { dismiss() }
        }
    }
}

import SwiftUI
import TetherTheme
import TetherCore

/// Edit… for a stopped Android emulator: its name, memory, processor cores and how it starts.
/// Changes apply at its next start. The internal storage is shown only: growing it loses recent
/// data, so it can't change here.
struct EditEmulatorSheet: View {
    let device: DeviceDescriptor
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var form: EditEmulatorForm?
    @State private var error: String?
    @State private var isSaving = false

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Text("Edit “\(device.name)”")
                .font(.headline)
                .padding([.horizontal, .top], 20)
            if let form {
                fields(Binding(get: { form }, set: { self.form = $0 }))
            } else {
                Form {
                    if let error {
                        Label(error, systemImage: "exclamationmark.triangle.fill")
                            .foregroundStyle(.theme.error)
                            .fixedSize(horizontal: false, vertical: true)
                    } else {
                        HStack {
                            Spacer()
                            ProgressView().controlSize(.small)
                            Spacer()
                        }
                    }
                }
                .formStyle(.grouped)
                .scrollDisabled(true)
            }
            HStack {
                Spacer()
                if isSaving { ProgressView().controlSize(.small) }
                Button("Cancel", role: .cancel) { dismiss() }
                    .keyboardShortcut(.cancelAction)
                Button("Save") { save() }
                    .keyboardShortcut(.defaultAction)
                    .tint(ThemeStyle(.accent))
                    .disabled(!(form?.canSave ?? false) || isSaving || device.state != .shutdown)
            }
            .padding([.horizontal, .bottom], 20)
        }
        .frame(width: 480)
        .fixedSize(horizontal: false, vertical: true)
        .task {
            do {
                form = EditEmulatorForm(try await model.devices.emulatorConfiguration(device.id))
            } catch {
                self.error = error.localizedDescription
            }
        }
    }

    private func fields(_ form: Binding<EditEmulatorForm>) -> some View {
        Form {
            Section {
                TextField("Name", text: form.configuration.name)
                if let problem = form.wrappedValue.nameProblem {
                    Text(problem)
                        .font(.callout)
                        .foregroundStyle(.theme.error)
                }
            }
            Section("Hardware") {
                Picker("Memory", selection: form.configuration.memoryMB) {
                    ForEach(form.wrappedValue.memoryChoices, id: \.self) { megabytes in
                        Text(EditEmulatorForm.sizeLabel(megabytes: megabytes)).tag(megabytes)
                    }
                }
                Picker("Processor Cores", selection: form.configuration.cores) {
                    ForEach(form.wrappedValue.coreChoices, id: \.self) { cores in
                        Text("\(cores)").tag(cores)
                    }
                }
                LabeledContent("Internal Storage") {
                    Text(EditEmulatorForm.sizeLabel(megabytes: form.wrappedValue.configuration.storageMB))
                        .foregroundStyle(.theme.secondaryText)
                }
            }
            Section {
                Picker("Boot", selection: form.configuration.bootOption) {
                    ForEach(EmulatorConfiguration.BootOption.allCases, id: \.self) { option in
                        Text(EditEmulatorForm.title(of: option)).tag(option)
                    }
                }
            } footer: {
                Text(footer(form.wrappedValue))
                    .font(.callout)
                    .foregroundStyle(.theme.secondaryText)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if device.state != .shutdown {
                Label("Shut down “\(device.name)” to change its settings.", systemImage: "info.circle")
                    .foregroundStyle(.theme.secondaryText)
            }
            if let error {
                Label(error, systemImage: "exclamationmark.triangle.fill")
                    .foregroundStyle(.theme.error)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .formStyle(.grouped)
        .scrollDisabled(true)
    }

    private func footer(_ form: EditEmulatorForm) -> String {
        var text = EditEmulatorForm.explanation(of: form.configuration.bootOption)
            + " Changes apply the next time it starts."
        if form.changesHardware {
            text += " Its saved state is for the old hardware, so that start is a cold boot."
        }
        return text
    }

    private func save() {
        guard let saved = form?.saved else { return }
        isSaving = true
        error = nil
        Task {
            error = await model.devices.configureEmulator(device.id, saved)
            isSaving = false
            if error == nil { dismiss() }
        }
    }
}

/// Duplicate… copies a stopped simulator or emulator, including its apps and data.
struct DuplicateDeviceSheet: View {
    let device: DeviceDescriptor
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var form: DuplicateDeviceForm
    @State private var error: String?
    @State private var progress = DuplicationProgress()
    @State private var copying: Task<Void, Never>?

    init(device: DeviceDescriptor, existing: [DeviceDescriptor]) {
        self.device = device
        _form = State(initialValue: DuplicateDeviceForm(source: device, existing: existing))
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Text("Duplicate “\(device.name)”")
                .font(.headline)
                .padding([.horizontal, .top], 20)
            Form {
                Section {
                    TextField("Name", text: $form.name)
                        .disabled(copying != nil)
                    if let avdID = form.avdID, avdID != form.trimmedName {
                        LabeledContent("AVD ID") {
                            Text(avdID)
                                .font(.caption.monospaced())
                                .foregroundStyle(.theme.secondaryText)
                                .textSelection(.enabled)
                        }
                    }
                    if let problem = form.nameProblem {
                        Text(problem)
                            .font(.callout)
                            .foregroundStyle(.theme.error)
                    }
                } footer: {
                    Text(form.isAndroid
                        ? "The copy has the same apps, data and settings. Saved states aren’t copied, so it starts with a cold boot."
                        : "The copy includes this simulator’s apps, data and settings. It has its own device identifier.")
                        .font(.callout)
                        .foregroundStyle(.theme.secondaryText)
                        .fixedSize(horizontal: false, vertical: true)
                }
                if copying != nil {
                    ProgressView("Copying…", value: form.isAndroid ? progress.fraction : nil)
                }
                if let error {
                    Label(error, systemImage: "exclamationmark.triangle.fill")
                        .foregroundStyle(.theme.error)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            .formStyle(.grouped)
            .scrollDisabled(true)
            HStack {
                Spacer()
                Button("Cancel", role: .cancel) {
                    // Stops a copy under way; what was copied is removed.
                    copying?.cancel()
                    dismiss()
                }
                .keyboardShortcut(.cancelAction)
                .disabled(!form.isAndroid && copying != nil)
                Button("Duplicate") { duplicate() }
                    .keyboardShortcut(.defaultAction)
                    .tint(ThemeStyle(.accent))
                    .disabled(!form.canDuplicate || copying != nil || device.state != .shutdown)
            }
            .padding([.horizontal, .bottom], 20)
        }
        .frame(width: 480)
        .fixedSize(horizontal: false, vertical: true)
        .interactiveDismissDisabled(copying != nil)
    }

    private func duplicate() {
        error = nil
        progress.fraction = 0
        let progress = progress
        copying = Task {
            let failure = await model.devices.duplicateDevice(device.id, name: form.trimmedName) { fraction in
                Task { @MainActor in progress.fraction = fraction }
            }
            guard !Task.isCancelled else { return }
            copying = nil
            error = failure
            if failure == nil { dismiss() }
        }
    }
}

/// How much of a duplication is done, from 0 to 1, updated as files are copied.
@MainActor @Observable
final class DuplicationProgress {
    var fraction = 0.0
}

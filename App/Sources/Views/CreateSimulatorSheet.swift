import SwiftUI
import TetherTheme
import TetherCore

/// Creates an Apple simulator or an Android emulator from a platform, device profile, and OS /
/// system image.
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
            VStack(alignment: .leading, spacing: 12) {
                Text(form.sheetTitle)
                    .font(.headline)
                if form.availablePlatforms.count > 1 {
                    PlatformPickerStrip(
                        platforms: form.availablePlatforms,
                        selection: form.selectedPlatform,
                        select: { form.selectPlatform($0) }
                    )
                }
            }
            .padding([.horizontal, .top], 20)
            Form {
                Picker(
                    form.devicePickerTitle,
                    selection: Binding(get: { form.choiceID }, set: { if let id = $0 { form.select(id) } })
                ) {
                    ForEach(form.choicesForSelectedPlatform) { choice in
                        Text(choice.displayName).tag(Optional(choice.id))
                    }
                }
                if let specs = form.selectedDeviceSpecs {
                    LabeledContent("Hardware") {
                        Text(specs)
                            .foregroundStyle(.theme.secondaryText)
                    }
                }
                Picker(form.runtimePickerTitle, selection: $form.runtimeID) {
                    ForEach(form.runtimes) { runtime in
                        Text(runtime.name).tag(Optional(runtime.id))
                    }
                }
                .disabled(form.runtimes.isEmpty)
                TextField("Name", text: Binding(get: { form.name }, set: { form.setName($0) }))
                if let avdID = form.androidAVDIDPreview, avdID != form.trimmedName {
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
                if form.selectedChoice != nil && form.runtimes.isEmpty {
                    Text(form.missingRuntimeMessage)
                        .font(.callout)
                        .foregroundStyle(.theme.secondaryText)
                        .fixedSize(horizontal: false, vertical: true)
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
        .frame(width: 480)
        .fixedSize(horizontal: false, vertical: true)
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

/// Platform selector tiles across the top of `CreateSimulatorSheet` (iOS, iPadOS, …, Android).
private struct PlatformPickerStrip: View {
    let platforms: [DevicePlatform]
    let selection: DevicePlatform?
    let select: (DevicePlatform) -> Void

    var body: some View {
        HStack(spacing: 6) {
            ForEach(platforms, id: \.self) { platform in
                let isSelected = platform == selection
                Button {
                    select(platform)
                } label: {
                    VStack(spacing: 4) {
                        Image(systemName: platform.symbolName)
                            .font(.system(size: 16, weight: .medium))
                            .frame(height: 18)
                        Text(platform.displayName)
                            .font(.caption.weight(isSelected ? .semibold : .medium))
                            .lineLimit(1)
                    }
                    .foregroundStyle(isSelected ? AnyShapeStyle(.theme.accent) : AnyShapeStyle(.primary))
                    .frame(maxWidth: .infinity)
                    .padding(.vertical, 8)
                    .padding(.horizontal, 4)
                    .background(
                        isSelected ? AnyShapeStyle(.theme.accent.opacity(0.14)) : AnyShapeStyle(.theme.controlFill),
                        in: .rect(cornerRadius: 8, style: .continuous)
                    )
                    .overlay {
                        RoundedRectangle(cornerRadius: 8, style: .continuous)
                            .strokeBorder(
                                isSelected ? AnyShapeStyle(.theme.accent) : AnyShapeStyle(.separator.opacity(0.5)),
                                lineWidth: isSelected ? 1.5 : 0.5
                            )
                    }
                    .contentShape(.rect(cornerRadius: 8, style: .continuous))
                }
                .buttonStyle(.plain)
                .accessibilityAddTraits(isSelected ? .isSelected : [])
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Platform")
    }
}

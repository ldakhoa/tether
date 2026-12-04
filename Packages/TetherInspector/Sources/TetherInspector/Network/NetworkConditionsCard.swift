import SwiftUI
import TetherCore

/// Slows or fails the device's traffic through Tether's proxy: a preset or custom values, an
/// optional host filter, and a switch. Shown above the request list while capturing.
struct NetworkConditionsCard: View {
    @Bindable var model: NetworkModel

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            InspectorCard {
                InspectorRow("Conditions", systemImage: "tortoise") {
                    InspectorPopUp("Conditions", selection: choice, valueTitle: model.conditionsChoice.title) {
                        ForEach(NetworkConditions.Preset.allCases) { preset in
                            Text(preset.title).tag(NetworkModel.ConditionsChoice.preset(preset))
                        }
                        Divider()
                        Text("Custom").tag(NetworkModel.ConditionsChoice.custom)
                    }
                    .help(choiceHelp)
                    Toggle("Network Conditions", isOn: isOn)
                        .toggleStyle(.switch)
                        .labelsHidden()
                        .controlSize(.small)
                        .help(model.conditionsAreOn ? "Lift the network conditions" : "Apply the network conditions")
                }
                if model.conditionsChoice == .custom {
                    RowDivider()
                    field("Latency", systemImage: "clock", text: $model.customLatencyText, prompt: "0", unit: "ms",
                          help: "Added once to each request and to each new HTTPS connection")
                    RowDivider()
                    field("Download", systemImage: "arrow.down", text: $model.customDownloadText, prompt: "No limit",
                          unit: "kbit/s", help: "Shared by every connection the device makes through the proxy")
                    RowDivider()
                    field("Upload", systemImage: "arrow.up", text: $model.customUploadText, prompt: "No limit",
                          unit: "kbit/s", help: "Shared by every connection the device makes through the proxy")
                    RowDivider()
                    field("Failure Rate", systemImage: "xmark.octagon", text: $model.customFailureText, prompt: "0",
                          unit: "%", help: "Share of new requests and HTTPS connections that fail with a connection error")
                }
                RowDivider()
                field("Hosts", systemImage: "globe", text: $model.conditionsHostsText, prompt: "All hosts", unit: nil,
                      width: 150, help: "Limit the conditions to these hosts, e.g. *.example.com, api.test")
            }
            .disabled(!model.status.isCapturing)
            note
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 8)
    }

    private var choice: Binding<NetworkModel.ConditionsChoice> {
        Binding(get: { model.conditionsChoice }, set: { choice in Task { await model.chooseConditions(choice) } })
    }

    private var isOn: Binding<Bool> {
        Binding(get: { model.conditionsAreOn }, set: { on in Task { await model.setConditionsOn(on) } })
    }

    private var choiceHelp: String {
        model.draftConditions?.summary ?? "Custom values"
    }

    private func field(
        _ title: String, systemImage: String, text: Binding<String>, prompt: String, unit: String?,
        width: CGFloat = 80, help: String
    ) -> some View {
        InspectorRow(title, systemImage: systemImage) {
            HStack(spacing: 4) {
                TextField(title, text: text, prompt: Text(prompt))
                    .textFieldStyle(.roundedBorder)
                    .multilineTextAlignment(.trailing)
                    .labelsHidden()
                    .frame(maxWidth: width)
                    .controlSize(.small)
                    .onSubmit { Task { await model.commitConditionEdits() } }
                if let unit {
                    Text(unit)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .frame(width: 34, alignment: .leading)
                }
            }
        }
        .help(help)
    }

    @ViewBuilder
    private var note: some View {
        if let message = model.conditionsValidationMessage ?? model.conditionsErrorMessage {
            Text(message)
                .font(.caption)
                .foregroundStyle(.red)
                .lineLimit(1...3)
                .padding(.leading, 4)
        }
        Text(scopeNote)
            .font(.caption)
            .foregroundStyle(.secondary)
            .lineLimit(1...4)
            .padding(.leading, 4)
    }

    private var scopeNote: String {
        let active = model.status.conditions.map { "On: \($0.summary). " } ?? ""
        return active
            + "Applies only to \(model.session.device.name)’s traffic through Tether’s proxy, until capture stops. "
            + "Requests it slows or fails are marked with a tortoise."
    }
}

import SwiftUI
import TetherCore

/// The URL field with a field per placeholder, Open, and the saved links.
struct DeepLinkCard: View {
    @Bindable var model: AppActionsModel
    @State private var isSaving = false

    var body: some View {
        ActionCard("Deep Links", unsupportedReason: model.unsupportedReason(for: .deepLink)) {
            VStack(alignment: .leading, spacing: 8) {
                HStack(spacing: 6) {
                    TextField("URL", text: $model.linkText, prompt: Text("myapp://product/{id}"))
                        .textFieldStyle(.roundedBorder)
                        .font(.callout.monospaced())
                        .autocorrectionDisabled()
                        .onSubmit { Task { await model.openLink() } }
                        .accessibilityLabel("Link URL")
                    Button("Open") { Task { await model.openLink() } }
                        .buttonStyle(.borderedProminent)
                        .disabled(!model.canOpenLink)
                        .help(model.isAndroid
                            ? "Open the deep link or App Link on the device"
                            : "Open the link on the device")
                }
                ForEach(model.linkPlaceholders, id: \.self) { name in
                    HStack(spacing: 6) {
                        Text("{\(name)}")
                            .font(.caption.monospaced())
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                            .truncationMode(.middle)
                            .frame(maxWidth: 96, alignment: .trailing)
                        TextField(name, text: placeholderBinding(name), prompt: Text("Value"))
                            .textFieldStyle(.roundedBorder)
                            .onSubmit { Task { await model.openLink() } }
                            .accessibilityLabel("Value for \(name)")
                    }
                }
                if let problem = model.linkProblem {
                    // Placeholders still to fill in are a next step, not a mistake.
                    let isWaitingForValues = model.linkPlaceholders.contains { (model.placeholderValues[$0] ?? "").isEmpty }
                    CardNote(problem, style: isWaitingForValues ? .secondary : .problem)
                } else if let url = model.resolvedLink, !model.linkPlaceholders.isEmpty {
                    CardNote("Opens \(url.absoluteString)")
                        .lineLimit(2)
                        .truncationMode(.middle)
                }
                HStack {
                    Spacer()
                    Button("Save Link…") { isSaving = true }
                        .disabled(model.linkText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                        .popover(isPresented: $isSaving, arrowEdge: .bottom) {
                            SaveNamePopover("Save Link", prompt: "Product page") { model.saveLink(named: $0) }
                        }
                }
            }
            .controlSize(.small)
            .padding(.vertical, 10)
            ActionStatusView(model: model, action: .deepLink, runningText: "Opening…")
            ForEach(model.savedLinks) { link in
                RowDivider()
                SavedLinkRow(model: model, link: link)
            }
        }
    }

    private func placeholderBinding(_ name: String) -> Binding<String> {
        Binding(
            get: { model.placeholderValues[name] ?? "" },
            set: { model.placeholderValues[name] = $0 }
        )
    }
}

private struct SavedLinkRow: View {
    let model: AppActionsModel
    let link: SavedDeepLink

    var body: some View {
        HStack(spacing: 6) {
            Button {
                model.useLink(link)
            } label: {
                VStack(alignment: .leading, spacing: 1) {
                    Text(link.name)
                        .lineLimit(1)
                        .truncationMode(.tail)
                    Text(link.url)
                        .font(.caption.monospaced())
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                        .truncationMode(.middle)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .contentShape(.rect)
            }
            .buttonStyle(.plain)
            .help("Put this link in the field")
            .accessibilityLabel("\(link.name), \(link.url)")
            .accessibilityHint("Puts the link in the field")
            Button("Open \(link.name)", systemImage: "arrow.up.forward.app") {
                Task { await model.openSavedLink(link) }
            }
            .help(DeepLinkTemplate.placeholders(in: link.url).isEmpty
                ? "Open on the device" : "Fill in the placeholders above, then open")
            Button("Delete \(link.name)", systemImage: "trash") { model.deleteLink(link) }
                .help("Delete this saved link")
        }
        .labelStyle(.iconOnly)
        .buttonStyle(.borderless)
        .frame(minHeight: 40)
        .contextMenu {
            Button("Put in Field") { model.useLink(link) }
            Button("Open") { Task { await model.openSavedLink(link) } }
            Button("Copy URL") { Pasteboard.copy(link.url) }
            Divider()
            Button("Delete", role: .destructive) { model.deleteLink(link) }
        }
    }
}

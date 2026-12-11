import SwiftUI
import TetherCore

/// The User Defaults sheet of an app: a filterable list of what the app saved, grouped like the
/// rest of the inspector, with editing, adding, deleting and a relaunch for the app.
struct UserDefaultsSheet: View {
    @Bindable var model: UserDefaultsModel
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        VStack(spacing: 0) {
            header
            controls
            if let message = model.errorMessage {
                ErrorBanner(message: message) { model.errorMessage = nil }
            }
            list
            Divider()
            footer
        }
        .frame(minWidth: 460, idealWidth: 520, minHeight: 440, idealHeight: 560)
        .task { await model.refresh() }
        .sheet(item: $model.draft) { _ in
            UserDefaultEditor(model: model)
        }
    }

    // MARK: Header and controls

    private var header: some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            VStack(alignment: .leading, spacing: 1) {
                Text("User Defaults")
                    .font(.headline)
                Text("\(model.app.name) · \(model.app.bundleID)")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                    .truncationMode(.middle)
            }
            Spacer()
            Button("Done") { dismiss() }
                .keyboardShortcut(.cancelAction)
        }
        .padding(.horizontal, 16)
        .padding(.top, 14)
        .padding(.bottom, 8)
    }

    private var controls: some View {
        VStack(spacing: 8) {
            if model.domains.count > 1 {
                Picker("Domain", selection: Binding(
                    get: { model.selectedDomain?.domain.name ?? "" },
                    set: { model.selectedDomainName = $0 }
                )) {
                    ForEach(model.domains) { Text(model.title(of: $0.domain)).tag($0.domain.name) }
                }
                .pickerStyle(.segmented)
                .labelsHidden()
                .help(model.selectedDomain.map { "\($0.domain.name) (\($0.domain.kind == .app ? "the app’s own preferences" : "an app group the app belongs to"))" } ?? "")
            }
            InspectorFilterField("Filter by key, type or value", text: $model.searchText)
        }
        .controlSize(.small)
        .padding(.horizontal, 16)
        .padding(.bottom, 6)
    }

    // MARK: List

    @ViewBuilder
    private var list: some View {
        let entries = model.visibleEntries
        Group {
            if !model.hasLoaded && model.domains.isEmpty {
                ProgressView()
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else if entries.isEmpty {
                ContentUnavailableView(
                    model.searchText.isEmpty ? "Nothing Saved" : "No Results",
                    systemImage: model.searchText.isEmpty ? "tray" : "magnifyingglass",
                    description: Text(model.searchText.isEmpty
                        ? "\(model.app.name) has not saved a preference in this domain. Add one with the + button."
                        : "No key, type or value matches “\(model.searchText)”.")
                )
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                ScrollView {
                    InspectorCard {
                        LazyVStack(spacing: 0) {
                            ForEach(Array(entries.enumerated()), id: \.element.id) { index, entry in
                                if index > 0 { RowDivider() }
                                EntryRow(entry: entry)
                                    .contentShape(.rect)
                                    .onTapGesture { model.beginEditing(entry) }
                                    .contextMenu { menuItems(for: entry) }
                                    .accessibilityAddTraits(.isButton)
                                    .accessibilityActions { menuItems(for: entry) }
                            }
                        }
                    }
                    .padding(.horizontal, 16)
                    .padding(.vertical, 6)
                }
            }
        }
    }

    @ViewBuilder
    private func menuItems(for entry: DefaultsEntry) -> some View {
        Button("Edit…") { model.beginEditing(entry) }
        Divider()
        Button("Copy Key") { Pasteboard.copy(entry.key) }
        Button("Copy Value") { Pasteboard.copy(entry.value.editableText) }
        Divider()
        Button("Delete", role: .destructive) { Task { await model.remove(entry) } }
    }

    // MARK: Footer

    private var footer: some View {
        HStack(spacing: 8) {
            Button("Add Key", systemImage: "plus") { model.beginAdding() }
                .help("Add a preference")
                .disabled(model.selectedDomain == nil)
            Button("Refresh", systemImage: "arrow.clockwise") { Task { await model.refresh() } }
                .help("Read the preferences again")
                .disabled(model.isLoading)
            if model.isLoading && model.hasLoaded {
                ProgressView().controlSize(.mini)
            }
            Spacer(minLength: 8)
            Text(hint)
                .font(.caption)
                .foregroundStyle(.secondary)
                .lineLimit(2)
                .multilineTextAlignment(.trailing)
                .frame(maxWidth: 240, alignment: .trailing)
            Button(model.isRelaunched ? "Relaunched" : "Relaunch App", systemImage: "arrow.clockwise.circle") {
                Task { await model.relaunch() }
            }
            .labelStyle(.titleOnly)
            .help("Quit \(model.app.name) if it is running and start it again so it reads what is saved")
            .disabled(model.isRelaunching)
            .buttonStyle(.borderedProminent)
            .tint(model.hasChanged && !model.isRelaunched ? .accentColor : .secondary)
        }
        .controlSize(.small)
        .labelStyle(.iconOnly)
        .padding(.horizontal, 16)
        .frame(height: 38)
    }

    private var hint: String {
        if model.isRelaunched { return "\(model.app.name) was launched again." }
        if model.hasChanged { return "A running app may not see this change. Relaunch it to be sure." }
        return "Changes are saved on the device at once."
    }
}

// MARK: Rows

private struct EntryRow: View {
    let entry: DefaultsEntry

    var body: some View {
        HStack(alignment: .center, spacing: 8) {
            VStack(alignment: .leading, spacing: 1) {
                Text(entry.key)
                    .font(.body.monospaced())
                    .lineLimit(1)
                    .truncationMode(.middle)
                Text(entry.value.kind.title)
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            .layoutPriority(1)
            Spacer(minLength: 8)
            Text(entry.value.summary)
                .font(.callout.monospaced())
                .foregroundStyle(.secondary)
                .lineLimit(1)
                .truncationMode(.tail)
                .frame(maxWidth: 220, alignment: .trailing)
        }
        .frame(minHeight: 44)
        .accessibilityElement(children: .combine)
        .accessibilityLabel("\(entry.key), \(entry.value.kind.title)")
        .accessibilityValue(entry.value.summary)
    }
}

extension DefaultsValue.Kind {
    /// The kind in words a person reads: "Integer", "Dictionary".
    var title: String {
        switch self {
        case .string: "String"
        case .integer: "Integer"
        case .real: "Real"
        case .bool: "Bool"
        case .date: "Date"
        case .data: "Data"
        case .array: "Array"
        case .dictionary: "Dictionary"
        }
    }
}

// MARK: Editor

/// The editor sheet over the list: the key, the kind of value and the value.
private struct UserDefaultEditor: View {
    @Bindable var model: UserDefaultsModel
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text(model.draft?.isNew == true ? "Add Preference" : "Edit Preference")
                .font(.headline)
            InspectorCard {
                VStack(spacing: 0) {
                    InspectorRow("Key") {
                        TextField("Key", text: draftBinding(\.key))
                            .textFieldStyle(.plain)
                            .font(.body.monospaced())
                            .multilineTextAlignment(.trailing)
                            .disabled(model.draft?.isNew != true)
                            .labelsHidden()
                    }
                    RowDivider()
                    InspectorRow("Type") {
                        InspectorPopUp(
                            "Type",
                            selection: Binding(
                                get: { model.draft?.kind ?? .string },
                                set: { model.changeDraftKind(to: $0) }),
                            valueTitle: (model.draft?.kind ?? .string).title
                        ) {
                            ForEach(DefaultsValue.Kind.allCases, id: \.self) { Text($0.title).tag($0) }
                        }
                    }
                }
            }
            valueEditor
            if let problem = model.draftProblem, hasStartedTyping {
                Label(problem, systemImage: "exclamationmark.circle")
                    .font(.callout)
                    .foregroundStyle(.red)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if let message = model.errorMessage {
                ErrorBanner(message: message) { model.errorMessage = nil }
                    .padding(.horizontal, -10)
            }
            HStack {
                if let kind = model.draft?.kind { Text(kindHint(kind)).font(.caption).foregroundStyle(.secondary) }
                Spacer()
                Button("Cancel") { dismiss() }
                    .keyboardShortcut(.cancelAction)
                Button("Save") { Task { await model.saveDraft() } }
                    .keyboardShortcut(.defaultAction)
                    .disabled(!model.canSaveDraft)
            }
        }
        .padding(16)
        .frame(width: 440)
    }

    /// A new key shows no complaint about its empty name until the person has typed something.
    private var hasStartedTyping: Bool {
        guard let draft = model.draft else { return false }
        return !draft.isNew || !draft.key.isEmpty || !draft.text.isEmpty
    }

    @ViewBuilder
    private var valueEditor: some View {
        switch model.draft?.kind ?? .string {
        case .bool:
            Picker("Value", selection: draftBinding(\.text)) {
                Text("true").tag("true")
                Text("false").tag("false")
            }
            .pickerStyle(.segmented)
        case .integer, .real, .date:
            TextField("Value", text: draftBinding(\.text))
                .textFieldStyle(.roundedBorder)
                .font(.body.monospaced())
        case .string, .data, .array, .dictionary:
            TextEditor(text: draftBinding(\.text))
                .font(.body.monospaced())
                .scrollContentBackground(.hidden)
                .padding(6)
                .frame(minHeight: 120, maxHeight: 220)
                .background(.fill.quaternary, in: .rect(cornerRadius: 8))
                .autocorrectionDisabled()
        }
    }

    private func kindHint(_ kind: DefaultsValue.Kind) -> String {
        switch kind {
        case .string: "Any text."
        case .integer: "A whole number."
        case .real: "A number with a fraction, such as 2.5."
        case .bool: "true or false."
        case .date: "An ISO 8601 date, such as 2024-05-06T07:08:09Z."
        case .data: "Base64 text."
        case .array: "A JSON list, such as [1, \"a\"]. Dates and data are {\"$date\": …} and {\"$data\": …}."
        case .dictionary: "A JSON object, such as {\"a\": 1}."
        }
    }

    private func draftBinding<Value>(_ keyPath: WritableKeyPath<UserDefaultsModel.Draft, Value>) -> Binding<Value> {
        Binding(
            get: { model.draft![keyPath: keyPath] },
            set: { model.draft?[keyPath: keyPath] = $0 }
        )
    }
}

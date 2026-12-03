import SwiftUI
import UniformTypeIdentifiers

/// The Appearance pane for the Settings window: appearance (match system, light, dark), a searchable
/// grid of theme cards with live previews, and import, export and deletion of custom themes.
///
/// Keyboard: Tab reaches the appearance control, the search field, the buttons and the grid; in the
/// grid the arrow keys choose a theme (the choice applies at once, like a radio group), Delete
/// removes a custom theme after confirmation, and Escape in the search field clears it.
/// VoiceOver: each card is one element ("Rosé Pine, light and dark, selected") with Export and
/// Delete as custom actions.
public struct ThemeSettingsView: View {
    @Bindable var store: ThemeStore

    @State private var query = ""
    @State private var isImporting = false
    @State private var exportDocument: ThemeJSONDocument?
    @State private var exportName = ""
    @State private var themePendingDeletion: Theme?
    @State private var importError: String?
    @State private var gridWidth: CGFloat = 600
    @FocusState private var isGridFocused: Bool
    @Environment(\.colorScheme) private var colorScheme

    private static let cardMinimumWidth: CGFloat = 150
    private static let cardSpacing: CGFloat = 12

    /// - Parameter initialQuery: text to start the search field with (for demos and screenshots).
    public init(store: ThemeStore, initialQuery: String = "") {
        self.store = store
        _query = State(initialValue: initialQuery)
    }

    public var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 22) {
                appearanceSection
                themesSection
            }
            .padding(20)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .frame(minWidth: 360, idealWidth: 640, minHeight: 420, idealHeight: 620)
        .fileImporter(isPresented: $isImporting, allowedContentTypes: [.json]) { result in
            importTheme(result)
        }
        .fileExporter(
            isPresented: Binding(get: { exportDocument != nil }, set: { if !$0 { exportDocument = nil } }),
            document: exportDocument,
            contentType: .json,
            defaultFilename: exportName
        ) { _ in
            exportDocument = nil
        }
        .confirmationDialog(
            "Delete “\(themePendingDeletion?.name ?? "")”?",
            isPresented: Binding(get: { themePendingDeletion != nil }, set: { if !$0 { themePendingDeletion = nil } }),
            presenting: themePendingDeletion
        ) { theme in
            Button("Delete Theme", role: .destructive) { store.deleteCustomTheme(id: theme.id) }
        } message: { _ in
            Text("The theme is removed from Tether. Files you exported are not affected.")
        }
        .alert(
            "Couldn’t Import the Theme",
            isPresented: Binding(get: { importError != nil }, set: { if !$0 { importError = nil } }),
            presenting: importError
        ) { _ in
            Button("OK") {}
        } message: { message in
            Text(message)
        }
    }

    // MARK: Appearance

    private var appearanceSection: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text("Appearance").font(.headline)
            Picker("Appearance", selection: $store.appearance) {
                ForEach(AppearancePreference.allCases) { preference in
                    Text(preference.displayName).tag(preference)
                }
            }
            .pickerStyle(.segmented)
            .labelsHidden()
            .fixedSize()
            .disabled(store.selectedTheme.onlyScheme != nil)
            .accessibilityHint("Chooses whether windows follow the system, or stay light or dark.")
            Text(appearanceNote)
                .font(.callout)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
        }
    }

    private var appearanceNote: String {
        let theme = store.selectedTheme
        if let only = theme.onlyScheme {
            return "\(theme.name) has only a \(only.rawValue) appearance, so windows stay \(only.rawValue) while it is selected."
        }
        let light = theme.light?.variantName
        let dark = theme.dark?.variantName
        if let light, let dark {
            return "\(theme.name) uses \(light) in light mode and \(dark) in dark mode."
        }
        return "Themes with both appearances follow this setting."
    }

    // MARK: Themes

    private var themesSection: some View {
        VStack(alignment: .leading, spacing: 12) {
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 8) {
                    Text("Theme").font(.headline)
                    Spacer(minLength: 12)
                    searchField.frame(width: 200)
                    actionButtons
                }
                VStack(alignment: .leading, spacing: 8) {
                    HStack {
                        Text("Theme").font(.headline)
                        Spacer()
                        actionButtons
                    }
                    searchField
                }
            }
            grid
            selectedThemeFooter
        }
    }

    private var searchField: some View {
        TextField("Search", text: $query, prompt: Text("Search Themes"))
            .textFieldStyle(.roundedBorder)
            .onExitCommand { query = "" }
            .accessibilityLabel("Search Themes")
    }

    private var actionButtons: some View {
        HStack(spacing: 8) {
            Button("Import…") { isImporting = true }
                .help("Add a theme from a JSON file")
            Button("Export…") { export(store.selectedTheme) }
                .disabled(store.selectedTheme.isSystem)
                .help("Save the selected theme as a JSON file")
        }
        .fixedSize()
    }

    private var visibleThemes: [Theme] {
        store.themes(matching: query)
    }

    private var columnCount: Int {
        max(1, Int((gridWidth + Self.cardSpacing) / (Self.cardMinimumWidth + Self.cardSpacing)))
    }

    @ViewBuilder
    private var grid: some View {
        let themes = visibleThemes
        Group {
            if themes.isEmpty {
                Text("No themes match “\(query)”.")
                    .foregroundStyle(.secondary)
                    .frame(maxWidth: .infinity, minHeight: 80)
            } else {
                LazyVGrid(
                    columns: Array(repeating: GridItem(.flexible(), spacing: Self.cardSpacing, alignment: .top), count: columnCount),
                    spacing: Self.cardSpacing
                ) {
                    ForEach(themes) { theme in
                        card(for: theme)
                    }
                }
            }
        }
        .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { gridWidth = $0 }
        .focusable()
        .focused($isGridFocused)
        .focusEffectDisabled()
        .onMoveCommand { direction in move(direction, in: themes) }
        .onDeleteCommand {
            if store.selectedTheme.isCustom { themePendingDeletion = store.selectedTheme }
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Themes")
    }

    private func card(for theme: Theme) -> some View {
        let isSelected = theme.id == store.selectedThemeID
        return ThemeCard(
            theme: theme,
            preview: theme.resolved(for: ThemeScheme(colorScheme)),
            isSelected: isSelected,
            showsFocus: isSelected && isGridFocused
        )
        .contentShape(.rect)
        .onTapGesture {
            store.selectedThemeID = theme.id
            isGridFocused = true
        }
        .contextMenu { menu(for: theme) }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(theme.name)
        .accessibilityValue(accessibilityValue(for: theme))
        .accessibilityAddTraits(isSelected ? [.isButton, .isSelected] : .isButton)
        .accessibilityAction { store.selectedThemeID = theme.id }
        .accessibilityActions {
            if !theme.isSystem {
                Button("Export…") { export(theme) }
            }
            if theme.isCustom {
                Button("Delete…") { themePendingDeletion = theme }
            }
        }
    }

    @ViewBuilder
    private func menu(for theme: Theme) -> some View {
        Button("Use Theme") { store.selectedThemeID = theme.id }
        if !theme.isSystem {
            Button("Export…") { export(theme) }
        }
        if theme.isCustom {
            Divider()
            Button("Delete…", role: .destructive) { themePendingDeletion = theme }
        }
    }

    private func accessibilityValue(for theme: Theme) -> String {
        var parts = [theme.onlyScheme.map { "\($0.displayName) only" } ?? "Light and dark"]
        if theme.isCustom { parts.append("custom") }
        return parts.joined(separator: ", ")
    }

    @ViewBuilder
    private var selectedThemeFooter: some View {
        let theme = store.selectedTheme
        if theme.isCustom {
            HStack {
                Text("“\(theme.name)” is a custom theme.")
                    .foregroundStyle(.secondary)
                Spacer()
                Button("Delete…", role: .destructive) { themePendingDeletion = theme }
            }
            .font(.callout)
        }
    }

    // MARK: Actions

    private func move(_ direction: MoveCommandDirection, in themes: [Theme]) {
        guard !themes.isEmpty else { return }
        let current = themes.firstIndex { $0.id == store.selectedThemeID }
        guard let current else {
            store.selectedThemeID = themes[0].id
            return
        }
        let step: Int
        switch direction {
        case .left: step = -1
        case .right: step = 1
        case .up: step = -columnCount
        case .down: step = columnCount
        @unknown default: step = 0
        }
        let next = current + step
        guard themes.indices.contains(next) else { return }
        store.selectedThemeID = themes[next].id
    }

    private func export(_ theme: Theme) {
        guard let data = store.exportData(for: theme) else { return }
        exportName = ThemeFile.suggestedFileName(for: theme)
        exportDocument = ThemeJSONDocument(data: data)
    }

    private func importTheme(_ result: Result<URL, any Error>) {
        do {
            let url = try result.get()
            let accessing = url.startAccessingSecurityScopedResource()
            defer { if accessing { url.stopAccessingSecurityScopedResource() } }
            let data = try Data(contentsOf: url)
            try store.importTheme(from: data, suggestedName: url.deletingPathExtension().lastPathComponent)
        } catch let error as ThemeImportError {
            importError = error.localizedDescription
        } catch {
            importError = error.localizedDescription
        }
    }
}

/// One theme in the grid: preview, name, and the appearances it offers.
struct ThemeCard: View {
    let theme: Theme
    let preview: ResolvedTheme
    let isSelected: Bool
    let showsFocus: Bool
    @Environment(\.theme) private var current

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            ThemePreview(theme: preview)
                .overlay {
                    RoundedRectangle(cornerRadius: 6)
                        .strokeBorder(.primary.opacity(0.12), lineWidth: 1)
                }
                .padding(3)
                .overlay {
                    RoundedRectangle(cornerRadius: 9)
                        .strokeBorder(isSelected ? current.color(.accent) : .clear, lineWidth: 2.5)
                }
                .overlay {
                    if showsFocus {
                        RoundedRectangle(cornerRadius: 11)
                            .strokeBorder(Color(nsColor: .keyboardFocusIndicatorColor), lineWidth: 3)
                            .padding(-3)
                    }
                }
            HStack(spacing: 4) {
                Text(theme.name)
                    .font(.callout)
                    .fontWeight(isSelected ? .semibold : .regular)
                    .lineLimit(1)
                    .truncationMode(.tail)
                if theme.isCustom {
                    Image(systemName: "person.crop.circle")
                        .foregroundStyle(.secondary)
                        .help("Custom theme")
                }
                Spacer(minLength: 2)
                ForEach(theme.schemes) { scheme in
                    Image(systemName: scheme == .light ? "sun.max" : "moon")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .help(scheme == .light ? "Has a light appearance" : "Has a dark appearance")
                }
            }
            .padding(.horizontal, 3)
        }
    }
}

/// A theme file for `fileExporter`.
struct ThemeJSONDocument: FileDocument {
    static let readableContentTypes: [UTType] = [.json]
    let data: Data

    init(data: Data) {
        self.data = data
    }

    init(configuration: ReadConfiguration) throws {
        data = configuration.file.regularFileContents ?? Data()
    }

    func fileWrapper(configuration: WriteConfiguration) throws -> FileWrapper {
        FileWrapper(regularFileWithContents: data)
    }
}

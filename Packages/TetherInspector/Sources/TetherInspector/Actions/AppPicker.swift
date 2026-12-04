import AppKit
import SwiftUI
import TetherCore

// MARK: - Filtering and sections

/// The apps a picker shows for a search: Developer Apps, then Other Apps, each in the order
/// given, without empty sections. Pure, so it can be tested without a view.
public struct AppPickerList: Equatable, Sendable {
    public enum SectionKind: String, Sendable {
        case developer, other

        public var title: String {
            switch self {
            case .developer: "Developer Apps"
            case .other: "Other Apps"
            }
        }
    }

    public struct Section: Identifiable, Equatable, Sendable {
        public let kind: SectionKind
        public let apps: [AppInfo]
        public var id: SectionKind { kind }
        public var title: String { kind.title }
    }

    public let sections: [Section]

    /// `query` matches when every word in it appears in the app's name or bundle ID, ignoring
    /// case and diacritics ("cafe" finds "Café"). An empty query keeps every app.
    public init(apps: [AppInfo], query: String) {
        let words = Self.words(in: query)
        let matching = words.isEmpty ? apps : apps.filter { Self.app($0, matches: words) }
        let developer = matching.filter(\.isDeveloperApp)
        let other = matching.filter { !$0.isDeveloperApp }
        sections = [Section(kind: .developer, apps: developer), Section(kind: .other, apps: other)]
            .filter { !$0.apps.isEmpty }
    }

    /// Every app shown, top to bottom.
    public var apps: [AppInfo] { sections.flatMap(\.apps) }
    public var isEmpty: Bool { sections.isEmpty }

    /// The bundle ID `offset` rows from `current` (down for positive), stopping at the ends. With
    /// nothing highlighted, down starts at the first row and up at the last.
    public func highlight(movingFrom current: String?, by offset: Int) -> String? {
        let ids = apps.map(\.bundleID)
        guard !ids.isEmpty else { return nil }
        guard let current, let index = ids.firstIndex(of: current) else {
            return offset >= 0 ? ids.first : ids.last
        }
        return ids[min(max(index + offset, 0), ids.count - 1)]
    }

    /// The row to highlight when the list appears or the search changes: the chosen app if it is
    /// shown, otherwise the first row.
    public func initialHighlight(selected: String?) -> String? {
        if let selected, apps.contains(where: { $0.bundleID == selected }) { return selected }
        return apps.first?.bundleID
    }

    static func words(in query: String) -> [String] {
        query.split(whereSeparator: \.isWhitespace).map(String.init)
    }

    static func app(_ app: AppInfo, matches words: [String]) -> Bool {
        words.allSatisfy { word in
            app.name.range(of: word, options: [.caseInsensitive, .diacriticInsensitive]) != nil
                || app.bundleID.range(of: word, options: [.caseInsensitive, .diacriticInsensitive]) != nil
        }
    }
}

// MARK: - Popover

/// A searchable list of apps in a popover, for choosing one app among hundreds.
///
/// The search field has focus: typing filters, ↑ and ↓ move the highlight, Return chooses the
/// highlighted app and Escape closes. Choosing an app closes the popover too.
struct AppPickerPopover: View {
    let apps: [AppInfo]
    let selected: String?
    let icons: [String: NSImage]
    /// Called when a row appears, so its icon can be fetched.
    let loadIcon: (AppInfo) -> Void
    let choose: (AppInfo) -> Void
    /// The search, kept by the caller so it can open the picker with one.
    @Binding var query: String
    @State private var highlighted: String?
    @Environment(\.dismiss) private var dismiss

    static let size = CGSize(width: 320, height: 500)

    init(
        apps: [AppInfo], selected: String?, icons: [String: NSImage], query: Binding<String>,
        loadIcon: @escaping (AppInfo) -> Void, choose: @escaping (AppInfo) -> Void
    ) {
        self.apps = apps
        self.selected = selected
        self.icons = icons
        self.loadIcon = loadIcon
        self.choose = choose
        _query = query
        _highlighted = State(initialValue: AppPickerList(apps: apps, query: query.wrappedValue).initialHighlight(selected: selected))
    }

    private var list: AppPickerList { AppPickerList(apps: apps, query: query) }

    var body: some View {
        let list = list
        VStack(spacing: 0) {
            AppPickerSearchField(
                text: $query,
                onMove: { offset in highlighted = list.highlight(movingFrom: highlighted, by: offset) },
                onSubmit: { if let app = list.apps.first(where: { $0.bundleID == highlighted }) { pick(app) } },
                onCancel: { dismiss() }
            )
            .padding(10)
            Divider()
            if list.isEmpty {
                ContentUnavailableView(
                    "No Apps Match", systemImage: "magnifyingglass",
                    description: Text("Check the spelling, or search by bundle ID.")
                )
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                rows(list)
            }
        }
        .frame(width: Self.size.width, height: Self.size.height)
        .onAppear { highlighted = list.initialHighlight(selected: selected) }
        .onChange(of: query) {
            highlighted = AppPickerList(apps: apps, query: query).initialHighlight(selected: selected)
        }
    }

    private func rows(_ list: AppPickerList) -> some View {
        ScrollViewReader { proxy in
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 0, pinnedViews: .sectionHeaders) {
                    ForEach(list.sections) { section in
                        Section {
                            ForEach(section.apps) { app in
                                AppPickerRow(
                                    app: app, icon: icons[app.bundleID],
                                    isSelected: app.bundleID == selected, isHighlighted: app.bundleID == highlighted
                                ) { pick(app) }
                                .id(app.bundleID)
                                .onHover { inside in if inside { highlighted = app.bundleID } }
                                .onAppear { loadIcon(app) }
                            }
                        } header: {
                            Text(section.title)
                                .font(.subheadline.weight(.medium))
                                .foregroundStyle(.secondary)
                                .frame(maxWidth: .infinity, alignment: .leading)
                                .padding(.horizontal, 10)
                                .padding(.top, 8)
                                .padding(.bottom, 4)
                                .background(.background)
                                .accessibilityAddTraits(.isHeader)
                        }
                    }
                }
                .padding(.horizontal, 6)
                .padding(.bottom, 6)
            }
            .onAppear { if let highlighted { proxy.scrollTo(highlighted, anchor: .center) } }
            .onChange(of: highlighted) { _, id in
                // Follow the keyboard; a hovered row is already in view.
                if let id { proxy.scrollTo(id) }
            }
        }
    }

    private func pick(_ app: AppInfo) {
        choose(app)
        dismiss()
    }
}

private struct AppPickerRow: View {
    let app: AppInfo
    let icon: NSImage?
    let isSelected: Bool
    let isHighlighted: Bool
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            HStack(spacing: 8) {
                AppIconView(app: app, icon: icon, side: 24)
                VStack(alignment: .leading, spacing: 1) {
                    Text(app.name)
                        .lineLimit(1)
                        .truncationMode(.tail)
                    Text(app.bundleID)
                        .font(.caption.monospaced())
                        .foregroundStyle(isHighlighted ? AnyShapeStyle(.primary.opacity(0.8)) : AnyShapeStyle(.secondary))
                        .lineLimit(1)
                        .truncationMode(.middle)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                Image(systemName: "checkmark")
                    .font(.callout.weight(.semibold))
                    .opacity(isSelected ? 1 : 0)
                    .accessibilityHidden(true)
            }
            .padding(.horizontal, 6)
            .frame(minHeight: 36)
            .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .foregroundStyle(isHighlighted ? AnyShapeStyle(.white) : AnyShapeStyle(.primary))
        .background(
            isHighlighted ? AnyShapeStyle(.tint) : AnyShapeStyle(.clear),
            in: .rect(cornerRadius: 6)
        )
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("\(app.name), \(app.bundleID)")
        .accessibilityAddTraits(isSelected ? [.isButton, .isSelected] : .isButton)
    }
}

/// The system search field, focused when it appears, that passes ↑, ↓, Return and Escape to the
/// list below it instead of handling them itself.
private struct AppPickerSearchField: NSViewRepresentable {
    @Binding var text: String
    let onMove: (Int) -> Void
    let onSubmit: () -> Void
    let onCancel: () -> Void

    func makeNSView(context: Context) -> NSSearchField {
        let field = FocusingSearchField()
        field.placeholderString = "Search Apps"
        field.sendsSearchStringImmediately = true
        field.delegate = context.coordinator
        field.setAccessibilityLabel("Search Apps")
        field.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        field.stringValue = text
        return field
    }

    func updateNSView(_ field: NSSearchField, context: Context) {
        context.coordinator.parent = self
        if field.stringValue != text { field.stringValue = text }
    }

    func makeCoordinator() -> Coordinator { Coordinator(parent: self) }

    final class Coordinator: NSObject, NSSearchFieldDelegate {
        var parent: AppPickerSearchField

        init(parent: AppPickerSearchField) { self.parent = parent }

        func controlTextDidChange(_ notification: Notification) {
            guard let field = notification.object as? NSSearchField else { return }
            parent.text = field.stringValue
        }

        func control(_ control: NSControl, textView: NSTextView, doCommandBy selector: Selector) -> Bool {
            switch selector {
            case #selector(NSResponder.moveUp(_:)): parent.onMove(-1)
            case #selector(NSResponder.moveDown(_:)): parent.onMove(1)
            case #selector(NSResponder.insertNewline(_:)): parent.onSubmit()
            case #selector(NSResponder.cancelOperation(_:)): parent.onCancel()
            default: return false
            }
            return true
        }
    }

    /// Takes focus as soon as it is in a window, with the cursor after any text already there.
    final class FocusingSearchField: NSSearchField {
        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            guard window != nil else { return }
            DispatchQueue.main.async { [weak self] in
                guard let self, let window = self.window else { return }
                window.makeFirstResponder(self)
                self.currentEditor()?.selectedRange = NSRange(location: self.stringValue.utf16.count, length: 0)
            }
        }
    }
}

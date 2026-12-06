import SwiftUI

/// The inspector column: the selected view's class and size, its identity, then the sections its
/// source reports (layout, appearance, text, constraints and so on), packed densely in titled
/// groups so that many properties can be read at a glance. Frames are laid out as X, Y, width
/// and height; colours show a swatch beside their hex value; long values wrap or are cut in the
/// middle, with the whole value as their help tag.
struct NodeInspector: View {
    let model: ViewInspectorModel
    @State private var filter = ""
    @State private var closedSections: Set<String> = []

    private var query: String { filter.trimmingCharacters(in: .whitespacesAndNewlines) }

    var body: some View {
        if let node = model.selectedNode {
            VStack(spacing: 0) {
                HStack(spacing: 5) {
                    Image(systemName: "magnifyingglass").foregroundStyle(.secondary)
                    TextField("Filter Properties", text: $filter)
                        .textFieldStyle(.plain)
                        .onExitCommand { filter = "" }
                    if !filter.isEmpty {
                        Button { filter = "" } label: {
                            Label("Clear Property Filter", systemImage: "xmark.circle.fill").labelStyle(.iconOnly)
                        }
                        .buttonStyle(.borderless)
                        .foregroundStyle(.secondary)
                    }
                }
                .padding(6)
                .background(.fill.quaternary, in: .rect(cornerRadius: 6))
                .padding(.horizontal, 12)
                .padding(.vertical, 8)
                Divider()
                ScrollView {
                    VStack(alignment: .leading, spacing: 12) {
                        header(node)
                        properties(for: node)
                    }
                    .padding(.horizontal, 12)
                    .padding(.vertical, 10)
                    .frame(maxWidth: .infinity, alignment: .leading)
                }
            }
            .controlSize(.small)
            .font(.callout)
        } else {
            ContentUnavailableView(
                "No Selection", systemImage: "cursorarrow.click",
                description: Text(
                    model.snapshot?.content == .accessibilityElements
                        ? "Click an element on the canvas or in the list." : "Click a view on the canvas or in the list."))
        }
    }

    private func identity(of node: ViewSnapshotNode) -> ViewDetailSection {
        let isElement = model.snapshot?.content == .accessibilityElements
        var rows: [ViewDetailRow] = []
        if !isElement {
            rows.append(ViewDetailRow(id: "class", title: "Class", value: node.className))
            if let subtitle = node.subtitle {
                rows.append(ViewDetailRow(id: "description", title: subtitleTitle(node.kind), value: subtitle))
            }
            if let address = node.address {
                rows.append(ViewDetailRow(id: "object", title: "Object ID", value: address))
            }
        }
        if let parentID = node.parentID, let parent = model.snapshot?.node(id: parentID) {
            rows.append(ViewDetailRow(id: "parent", title: "Parent", value: parent.className, linkedNodeID: parentID))
        }
        rows.append(ViewDetailRow(id: "level", title: "Level", value: level(of: node).formatted()))
        return ViewDetailSection(id: "node-identity", title: isElement ? "Hierarchy" : "Identity", rows: rows)
    }

    private func header(_ node: ViewSnapshotNode) -> some View {
        HStack(spacing: 8) {
            Image(systemName: node.kind.systemImage)
                .font(.title3)
                .foregroundStyle(.tint)
                .frame(width: 24)
            VStack(alignment: .leading, spacing: 1) {
                Text(node.className)
                    .font(.headline)
                    .lineLimit(1)
                    .truncationMode(.middle)
                    .help(node.className)
                Text(
                    ViewValueFormat.size(node.frame.size) + (node.isEffectivelyHidden ? " · Hidden" : "")
                        + (node.isClipped ? " · Clipped" : ""))
                    .font(.caption)
                    .monospacedDigit()
                    .foregroundStyle(.secondary)
            }
        }
        .padding(.horizontal, 2)
    }

    /// The level the node is drawn on in the canvas now.
    private func level(of node: ViewSnapshotNode) -> Int {
        let id = model.canvasItemID(containing: node.id)
        return model.scene.first { $0.id == id }?.level ?? node.level
    }

    private func subtitleTitle(_ kind: ViewNodeKind) -> String {
        switch kind {
        case .label, .button, .textField, .textView: "Text"
        case .controllerView: "View Controller"
        case .image: "Image"
        default: "Description"
        }
    }

    @ViewBuilder private func properties(for node: ViewSnapshotNode) -> some View {
        let identity = identity(of: node)
        let details = if case .loaded(let details) = model.details { details } else { [ViewDetailSection]() }
        let sections = Self.filtered([identity] + details, by: query)
        ForEach(sections) { section($0) }
        switch model.details {
        case .none, .loaded:
            if sections.isEmpty { Text("No matching properties").foregroundStyle(.secondary) }
        case .loading:
            HStack {
                Spacer()
                ProgressView().controlSize(.small)
                Spacer()
            }
            .padding(.vertical, 6)
        case .failed(let message):
            InspectorGroup(title: "Properties", systemImage: "list.bullet", isExpanded: .constant(true)) {
                Text(message)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.vertical, 3)
            }
        }
    }

    static func filtered(_ sections: [ViewDetailSection], by query: String) -> [ViewDetailSection] {
        guard !query.isEmpty else { return sections }
        return sections.compactMap { section in
            if section.title.localizedStandardContains(query) { return section }
            var result = section
            result.rows = section.rows.filter {
                $0.title.localizedStandardContains(query) || $0.value.localizedStandardContains(query)
            }
            return result.rows.isEmpty ? nil : result
        }
    }

    private func section(_ section: ViewDetailSection) -> some View {
        InspectorGroup(
            title: section.title, systemImage: Self.systemImage(forSection: section.title),
            isExpanded: Binding(
                get: { !query.isEmpty || !closedSections.contains(section.id) },
                set: { opened in
                    guard query.isEmpty else { return }
                    if opened { closedSections.remove(section.id) } else { closedSections.insert(section.id) }
                })
        ) {
            ForEach(section.rows) { row in
                switch row.style {
                case .code, .dimmedCode:
                    ConstraintRowView(row: row, model: model)
                case .plain, .warning:
                    if let rect = row.rect {
                        RectRowView(title: row.title, rect: rect)
                    } else {
                        DetailRowView(row: row, select: link(for: row))
                    }
                }
            }
        }
    }

    /// For a row naming another node on the canvas: selects it.
    private func link(for row: ViewDetailRow) -> (() -> Void)? {
        guard let id = row.linkedNodeID, model.snapshot?.node(id: id) != nil else { return nil }
        return { model.select(id) }
    }

    /// An SF Symbol for a group of properties, from its title. Sources name their groups freely
    /// (LookinServer's and the probe's groups, the accessibility element's), so this goes by the
    /// words in the title, most specific first, and falls back to a plain list.
    static func systemImage(forSection title: String) -> String {
        let words = title.lowercased()
        let rules: [(String, String)] = [
            ("constraint", "align.horizontal.left"),
            ("accessib", "accessibility"),
            ("text field", "character.cursor.ibeam"),
            ("text view", "text.alignleft"),
            ("scroll", "scroll"),
            ("stack", "square.stack"),
            ("collection", "list.bullet.rectangle"),
            ("table", "list.bullet.rectangle"),
            ("image", "photo"),
            ("switch", "switch.2"),
            ("button", "button.horizontal"),
            ("control", "slider.horizontal.3"),
            ("label", "textformat"),
            ("text", "textformat"),
            ("font", "textformat"),
            ("layout", "ruler"),
            ("geometry", "ruler"),
            ("layer", "square.3.layers.3d"),
            ("appearance", "paintpalette"),
            ("color", "paintpalette"),
            ("shadow", "shadow"),
            ("identity", "info.circle"),
            ("hierarchy", "list.bullet.indent"),
            ("relation", "list.bullet.indent"),
            ("class", "info.circle"),
            ("view", "eye"),
            ("interaction", "hand.tap"),
            ("gesture", "hand.tap"),
        ]
        return rules.first { words.contains($0.0) }?.1 ?? "list.bullet"
    }
}

/// A titled group of properties: a small symbol and the title, over a rounded card of compact
/// rows, in the style of the device window's inspector.
private struct InspectorGroup<Content: View>: View {
    let title: String
    let systemImage: String
    @Binding var isExpanded: Bool
    @ViewBuilder var content: Content

    var body: some View {
        DisclosureGroup(isExpanded: $isExpanded) {
            VStack(alignment: .leading, spacing: 0) {
                content
            }
            .padding(.horizontal, 8)
            .padding(.vertical, 4)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(.fill.quaternary, in: .rect(cornerRadius: 8))
        } label: {
            Label(title, systemImage: systemImage)
                .font(.subheadline.weight(.semibold))
                .foregroundStyle(.secondary)
                .lineLimit(1)
                .padding(.leading, 2)
                .accessibilityAddTraits(.isHeader)
        }
    }
}

/// A layout constraint as one line of code. Hovering it draws it on the canvas and highlights
/// the other view it names; clicking it keeps it drawn; the arrow selects the other view.
struct ConstraintRowView: View {
    let row: ViewDetailRow
    let model: ViewInspectorModel

    private var isPinned: Bool { model.pinnedConstraintRowID == row.id }
    private var isHovered: Bool { model.hoveredConstraintRowID == row.id }
    private var linkedNode: ViewSnapshotNode? { row.linkedNodeID.flatMap { model.snapshot?.node(id: $0) } }

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 4) {
            Text(row.title)
                .font(.caption.monospaced())
                .foregroundStyle(row.style == .dimmedCode ? .secondary : .primary)
                .lineLimit(3)
                .truncationMode(.middle)
                .frame(maxWidth: .infinity, alignment: .leading)
            if let node = linkedNode {
                Button {
                    model.select(node.id)
                } label: {
                    Image(systemName: "arrow.right.circle")
                        .imageScale(.small)
                }
                .buttonStyle(.borderless)
                .help("Select \(node.className)")
                .accessibilityLabel("Select \(node.className)")
            }
        }
        .padding(.vertical, 3)
        .padding(.horizontal, 4)
        .background(
            RoundedRectangle(cornerRadius: 5)
                .fill(
                    isPinned
                        ? AnyShapeStyle(.tint.opacity(0.2))
                        : isHovered ? AnyShapeStyle(.fill.tertiary) : AnyShapeStyle(.clear))
        )
        .padding(.horizontal, -4)
        .contentShape(Rectangle())
        .onTapGesture { model.toggleConstraint(row.id) }
        .onHover { inside in
            if inside {
                model.hoverRow(row)
            } else if model.hoveredConstraintRowID == row.id {
                model.hoverRow(nil)
            }
        }
        .help(row.style == .dimmedCode ? "Doesn’t decide the frame: inactive, or outweighed by a stronger constraint" : row.title)
        .accessibilityElement(children: .contain)
        .accessibilityAddTraits(isPinned ? [.isSelected] : [])
        .accessibilityAction(named: isPinned ? "Stop Showing on Canvas" : "Show on Canvas") {
            model.toggleConstraint(row.id)
        }
    }
}

/// One property: its title and value on one line when both fit, as in any inspector; otherwise
/// the value goes under its title, where it has the row's whole width, rather than wrapping
/// beside it (a frame such as "(268, 354) 102 × 36" at the column's narrowest).
struct DetailRowView: View {
    let row: ViewDetailRow
    /// For a value naming another node: shown as a link that selects it.
    var select: (() -> Void)?

    var body: some View {
        ViewThatFits(in: .horizontal) {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                title
                Spacer(minLength: 8)
                value
                    .lineLimit(1)
                    .fixedSize()
            }
            VStack(alignment: .leading, spacing: 1) {
                title
                value
                    .lineLimit(4)
                    .truncationMode(.middle)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
        .padding(.vertical, 2.5)
        .help("\(row.title): \(row.value)")
    }

    @ViewBuilder private var title: some View {
        if row.style == .warning {
            Label {
                Text(row.title)
            } icon: {
                Image(systemName: "exclamationmark.triangle.fill")
                    .foregroundStyle(.yellow)
            }
        } else {
            Text(row.title)
                .foregroundStyle(.secondary)
        }
    }

    private var value: some View {
        HStack(spacing: 5) {
            if let color = row.color {
                ColorSwatch(color: color)
            }
            if let select {
                Button(row.value, action: select)
                    .buttonStyle(.link)
                    .help("Select \(row.value)")
            } else if let flag = row.flag {
                Image(systemName: flag ? "checkmark.circle.fill" : "minus.circle")
                    .foregroundStyle(flag ? Color.accentColor : Color.secondary)
                    .accessibilityLabel(row.value)
            } else {
                Text(row.value)
                    .monospacedDigit()
                    .textSelection(.enabled)
            }
        }
    }
}

/// A rectangle as four numbers, X and Y over width and height, beside its title when they fit
/// and under it otherwise.
struct RectRowView: View {
    let title: String
    let rect: CGRect

    var body: some View {
        ViewThatFits(in: .horizontal) {
            HStack(alignment: .top, spacing: 8) {
                Text(title)
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                    .padding(.top, 2)
                Spacer(minLength: 4)
                grid
                    .fixedSize()
            }
            VStack(alignment: .leading, spacing: 3) {
                Text(title)
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                grid
            }
        }
        .padding(.vertical, 3)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(title)
        .accessibilityValue(ViewValueFormat.rect(rect))
        .help("\(title): \(ViewValueFormat.rect(rect))")
    }

    private var grid: some View {
        Grid(horizontalSpacing: 4, verticalSpacing: 3) {
            GridRow {
                cell("X", rect.minX)
                cell("Y", rect.minY)
            }
            GridRow {
                cell("W", rect.width)
                cell("H", rect.height)
            }
        }
    }

    private func cell(_ letter: String, _ value: CGFloat) -> some View {
        HStack(spacing: 4) {
            Text(letter)
                .font(.caption2.weight(.medium))
                .foregroundStyle(.tertiary)
            Spacer(minLength: 2)
            Text(ViewValueFormat.number(value))
                .monospacedDigit()
                .lineLimit(1)
                .textSelection(.enabled)
        }
        .padding(.horizontal, 5)
        .padding(.vertical, 1.5)
        .frame(minWidth: 62)
        .background(.fill.tertiary, in: .rect(cornerRadius: 4))
    }
}

private struct ColorSwatch: View {
    let color: ViewDetailColor

    var body: some View {
        RoundedRectangle(cornerRadius: 3)
            .fill(Color(.sRGB, red: color.red, green: color.green, blue: color.blue, opacity: color.alpha))
            .frame(width: 12, height: 12)
            .overlay(RoundedRectangle(cornerRadius: 3).strokeBorder(.separator))
    }
}

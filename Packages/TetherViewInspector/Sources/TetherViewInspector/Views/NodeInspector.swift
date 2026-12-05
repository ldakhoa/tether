import SwiftUI

/// The inspector column: the selected view's class and identity, then the sections its source
/// reports (layout, appearance, text and so on).
struct NodeInspector: View {
    let model: ViewInspectorModel

    var body: some View {
        if let node = model.selectedNode {
            Form {
                Section {
                    header(node)
                }
                if model.snapshot?.content == .accessibilityElements {
                    // The element's own Identity section (role, label, identifier and so on)
                    // follows; this one only places it.
                    Section("Hierarchy") {
                        parentRow(node)
                        levelRow(node)
                    }
                } else {
                    viewIdentity(node)
                }
                details
            }
            .formStyle(.grouped)
        } else {
            ContentUnavailableView(
                "No Selection", systemImage: "cursorarrow.click",
                description: Text(
                    model.snapshot?.content == .accessibilityElements
                        ? "Click an element on the canvas or in the list." : "Click a view on the canvas or in the list."))
        }
    }

    @ViewBuilder private func parentRow(_ node: ViewSnapshotNode) -> some View {
        if let parentID = node.parentID, let parent = model.snapshot?.node(id: parentID) {
            LabeledContent("Parent") {
                Button(parent.className) { model.select(parentID) }
                    .buttonStyle(.link)
                    .help("Select \(parent.className)")
            }
        }
    }

    private func levelRow(_ node: ViewSnapshotNode) -> some View {
        LabeledContent("Level") {
            Text(level(of: node), format: .number)
                .monospacedDigit()
        }
    }

    private func viewIdentity(_ node: ViewSnapshotNode) -> some View {
        Section("Identity") {
            LabeledContent("Class") {
                // Private classes run long and have no spaces to wrap at.
                Text(node.className)
                    .lineLimit(2)
                    .truncationMode(.middle)
                    .textSelection(.enabled)
                    .multilineTextAlignment(.trailing)
            }
            if let subtitle = node.subtitle {
                LabeledContent(subtitleTitle(node.kind)) {
                    Text(subtitle)
                        .lineLimit(3)
                        .truncationMode(.middle)
                        .textSelection(.enabled)
                        .multilineTextAlignment(.trailing)
                }
            }
            if let address = node.address {
                LabeledContent("Object ID") {
                    Text(address)
                        .monospacedDigit()
                        .textSelection(.enabled)
                }
            }
            parentRow(node)
            levelRow(node)
        }
    }

    private func header(_ node: ViewSnapshotNode) -> some View {
        HStack(spacing: 10) {
            Image(systemName: node.kind.systemImage)
                .font(.title2)
                .foregroundStyle(.tint)
                .frame(width: 30)
            VStack(alignment: .leading, spacing: 2) {
                Text(node.className)
                    .font(.headline)
                    .lineLimit(1)
                    .truncationMode(.middle)
                Text(
                    ViewValueFormat.size(node.frame.size) + (node.isEffectivelyHidden ? " · Hidden" : "")
                        + (node.isClipped ? " · Clipped" : ""))
                    .font(.subheadline)
                    .monospacedDigit()
                    .foregroundStyle(.secondary)
            }
        }
    }

    /// The level the node is drawn on in the canvas now.
    private func level(of node: ViewSnapshotNode) -> Int {
        model.scene.first { $0.id == node.id }?.level ?? node.level
    }

    private func subtitleTitle(_ kind: ViewNodeKind) -> String {
        switch kind {
        case .label, .button, .textField, .textView: "Text"
        case .controllerView: "View Controller"
        case .image: "Image"
        default: "Description"
        }
    }

    @ViewBuilder private var details: some View {
        switch model.details {
        case .none:
            EmptyView()
        case .loading:
            Section {
                HStack {
                    Spacer()
                    ProgressView().controlSize(.small)
                    Spacer()
                }
            }
        case .failed(let message):
            Section("Properties") {
                Text(message)
                    .foregroundStyle(.secondary)
            }
        case .loaded(let sections):
            ForEach(sections) { section in
                Section(section.title) {
                    ForEach(section.rows) { row in
                        switch row.style {
                        case .code, .dimmedCode:
                            ConstraintRowView(row: row, model: model)
                        case .plain, .warning:
                            DetailRowView(row: row, select: link(for: row))
                        }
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
}

/// A layout constraint as one line of code. Hovering it draws it on the canvas and highlights
/// the other view it names; clicking it keeps it drawn; the arrow selects the other view.
struct ConstraintRowView: View {
    let row: ViewDetailRow
    let model: ViewInspectorModel

    private var isPinned: Bool { model.pinnedConstraintRowID == row.id }
    private var linkedNode: ViewSnapshotNode? { row.linkedNodeID.flatMap { model.snapshot?.node(id: $0) } }

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 6) {
            Text(row.title)
                .font(.callout.monospaced())
                .foregroundStyle(row.style == .dimmedCode ? .secondary : .primary)
                .lineLimit(3)
                .truncationMode(.middle)
                .frame(maxWidth: .infinity, alignment: .leading)
            if let node = linkedNode {
                Button {
                    model.select(node.id)
                } label: {
                    Image(systemName: "arrow.right.circle")
                }
                .buttonStyle(.borderless)
                .help("Select \(node.className)")
                .accessibilityLabel("Select \(node.className)")
            }
        }
        .padding(.vertical, 2)
        .padding(.horizontal, 4)
        .background(
            RoundedRectangle(cornerRadius: 4)
                .fill(isPinned ? AnyShapeStyle(.tint.opacity(0.18)) : AnyShapeStyle(.clear))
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
        .help(row.style == .dimmedCode ? "Doesn’t decide the frame: inactive, or outweighed by a stronger constraint" : "")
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
            HStack(spacing: 8) {
                title
                Spacer(minLength: 8)
                value
                    .lineLimit(1)
                    .fixedSize()
            }
            VStack(alignment: .leading, spacing: 2) {
                title
                value
                    .lineLimit(4)
                    .truncationMode(.middle)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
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
        }
    }

    private var value: some View {
        HStack(spacing: 6) {
            if let color = row.color {
                ColorSwatch(color: color)
            }
            if let select {
                Button(row.value, action: select)
                    .buttonStyle(.link)
                    .help("Select \(row.value)")
            } else {
                Text(row.value)
                    .monospacedDigit()
                    .textSelection(.enabled)
            }
        }
    }
}

private struct ColorSwatch: View {
    let color: ViewDetailColor

    var body: some View {
        RoundedRectangle(cornerRadius: 3)
            .fill(Color(.sRGB, red: color.red, green: color.green, blue: color.blue, opacity: color.alpha))
            .frame(width: 14, height: 14)
            .overlay(RoundedRectangle(cornerRadius: 3).strokeBorder(.separator))
    }
}

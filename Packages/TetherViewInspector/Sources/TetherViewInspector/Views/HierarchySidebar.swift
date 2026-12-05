import AppKit
import SwiftUI

/// The outline of the hierarchy: each view's class, its text or role, and an icon for its kind;
/// hidden views are dimmed. Selecting a row selects the view on the canvas and the other way
/// round; the filter at the bottom keeps matching views and their ancestors.
struct HierarchySidebar: View {
    @Bindable var model: ViewInspectorModel

    var body: some View {
        ScrollViewReader { proxy in
            List(selection: $model.selectedID) {
                ForEach(model.rows) { row in
                    OutlineRowView(row: row, model: model)
                        .tag(row.id)
                        .id(row.id)
                }
            }
            .listStyle(.sidebar)
            // Hierarchies run deep and long: compact rows, as in Xcode's navigators.
            .environment(\.sidebarRowSize, .small)
            .onChange(of: model.selectedID) { _, id in
                guard let id else { return }
                // After the ancestors open and the row exists.
                Task { @MainActor in proxy.scrollTo(id) }
            }
        }
        .overlay {
            if model.rows.isEmpty, model.snapshot != nil, !model.filterText.isEmpty {
                ContentUnavailableView.search(text: model.filterText)
            }
        }
        .safeAreaInset(edge: .bottom, spacing: 0) {
            VStack(spacing: 0) {
                Divider()
                HStack(spacing: 8) {
                    TextField(filterPrompt, text: $model.filterText)
                        .textFieldStyle(.roundedBorder)
                        .controlSize(.small)
                    Text(countText)
                        .font(.caption)
                        .monospacedDigit()
                        .foregroundStyle(.secondary)
                        .fixedSize()
                }
                .padding(.horizontal, 10)
                .padding(.vertical, 7)
            }
            .background(.bar)
        }
    }

    private var isElements: Bool { model.snapshot?.content == .accessibilityElements }

    private var filterPrompt: String {
        isElements ? "Filter by role, label or identifier" : "Filter by class, text or address"
    }

    private var countText: String {
        let total = model.nodeCount
        if model.filterText.trimmingCharacters(in: .whitespaces).isEmpty {
            if isElements { return total == 1 ? "1 element" : "\(total) elements" }
            return total == 1 ? "1 view" : "\(total) views"
        }
        return "\(model.shownRowCount) of \(total)"
    }
}

private struct OutlineRowView: View {
    let row: ViewInspectorModel.OutlineRow
    let model: ViewInspectorModel

    var body: some View {
        HStack(spacing: 4) {
            Color.clear.frame(width: CGFloat(row.depth) * 8, height: 1)
            disclosure
            Image(systemName: row.kind.systemImage)
                .foregroundStyle(.secondary)
                .frame(width: 18)
            Text(row.className)
                .lineLimit(1)
                .layoutPriority(1)
            if let subtitle = row.subtitle {
                Text(subtitle)
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                    .truncationMode(.tail)
            }
        }
        .opacity(row.isHidden ? 0.45 : 1)
        .help(row.subtitle.map { "\(row.className) — \($0)" } ?? row.className)
    }

    @ViewBuilder private var disclosure: some View {
        if row.hasChildren {
            Button {
                if NSEvent.modifierFlags.contains(.option) {
                    model.setExpandedRecursively(row.id, !row.isExpanded)
                } else {
                    model.toggleExpanded(row.id)
                }
            } label: {
                Image(systemName: "chevron.right")
                    .font(.system(size: 9, weight: .semibold))
                    .foregroundStyle(.secondary)
                    .rotationEffect(.degrees(row.isExpanded ? 90 : 0))
                    .frame(width: 12, height: 16)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(row.isExpanded ? "Collapse" : "Expand")
        } else {
            Color.clear.frame(width: 12, height: 16)
        }
    }
}

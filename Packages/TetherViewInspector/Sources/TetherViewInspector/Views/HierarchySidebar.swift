import AppKit
import SwiftUI

/// The outline of the hierarchy (`HierarchyOutline`): each view's class, its text or role, and an
/// icon for its kind; hidden views are dimmed. Selecting a row selects the view on the canvas and
/// the other way round, and so does pointing at one; the filter at the bottom keeps matching
/// views and their ancestors.
struct HierarchySidebar: View {
    @Bindable var model: ViewInspectorModel

    var body: some View {
        HierarchyOutline(model: model)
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

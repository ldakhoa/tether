import SwiftUI

/// The inspector's grouped style: an optional caption above a rounded card of rows.
struct InspectorCard<Content: View>: View {
    var title: String?
    @ViewBuilder var content: Content

    init(_ title: String? = nil, @ViewBuilder content: () -> Content) {
        self.title = title
        self.content = content()
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            if let title {
                Text(title)
                    .font(.subheadline.weight(.medium))
                    .foregroundStyle(.secondary)
                    .padding(.leading, 4)
                    .accessibilityAddTraits(.isHeader)
            }
            VStack(alignment: .leading, spacing: 0) {
                content
            }
            .padding(.horizontal, 10)
            .background(.fill.quaternary, in: .rect(cornerRadius: 12))
        }
    }
}

/// One 44-point row: a leading glyph, the name, and a control at the trailing edge.
struct InspectorRow<Trailing: View>: View {
    @Environment(\.isEnabled) private var isEnabled
    let title: String
    var systemImage: String?
    @ViewBuilder var trailing: Trailing

    init(_ title: String, systemImage: String? = nil, @ViewBuilder trailing: () -> Trailing) {
        self.title = title
        self.systemImage = systemImage
        self.trailing = trailing()
    }

    var body: some View {
        HStack(spacing: 8) {
            if let systemImage {
                Image(systemName: systemImage)
                    .font(.body)
                    .frame(width: 20)
                    .accessibilityHidden(true)
            }
            Text(title)
                .lineLimit(1)
                .truncationMode(.middle)
                .layoutPriority(1)
            Spacer(minLength: 8)
            trailing
        }
        .foregroundStyle(isEnabled ? .primary : .tertiary)
        .frame(minHeight: 44)
    }
}

extension InspectorRow where Trailing == EmptyView {
    init(_ title: String, systemImage: String? = nil) {
        self.init(title, systemImage: systemImage) { EmptyView() }
    }
}

/// The hairline between two rows of a card.
struct RowDivider: View {
    var body: some View {
        Divider()
    }
}

/// A trailing value in secondary text, as in the Info tab.
struct RowValue: View {
    let text: String

    init(_ text: String) { self.text = text }

    var body: some View {
        Text(text)
            .foregroundStyle(.secondary)
            .lineLimit(1)
            .truncationMode(.middle)
    }
}

/// A row's trailing pop-up: the chosen value in primary text, then the up-down chevrons in a
/// small rounded box. The menu lists `content` with a checkmark on the chosen item.
struct InspectorPopUp<Value: Hashable, Content: View>: View {
    let title: String
    @Binding var selection: Value
    let valueTitle: String
    @ViewBuilder var content: Content

    init(_ title: String, selection: Binding<Value>, valueTitle: String, @ViewBuilder content: () -> Content) {
        self.title = title
        _selection = selection
        self.valueTitle = valueTitle
        self.content = content()
    }

    var body: some View {
        PopUpMenu(title, selection: $selection, valueTitle: valueTitle) { content }
            .frame(maxWidth: 150, alignment: .trailing)
            .fixedSize(horizontal: false, vertical: true)
    }
}

/// The inspector's pop-up button, wherever it sits: the chosen value as text, then the up-down
/// chevrons in a small rounded box, with no bezel and no accent tint. The menu lists `content`
/// with a checkmark on the chosen item. `font` sets the value's text style (a section pop-up
/// that heads a list uses a heavier one).
struct PopUpMenu<Value: Hashable, Content: View>: View {
    let title: String
    @Binding var selection: Value
    let valueTitle: String
    var font: Font?
    @ViewBuilder var content: Content

    init(
        _ title: String, selection: Binding<Value>, valueTitle: String, font: Font? = nil,
        @ViewBuilder content: () -> Content
    ) {
        self.title = title
        _selection = selection
        self.valueTitle = valueTitle
        self.font = font
        self.content = content()
    }

    var body: some View {
        Menu {
            Picker(title, selection: $selection) { content }
                .pickerStyle(.inline)
                .labelsHidden()
        } label: {
            HStack(spacing: 8) {
                Text(valueTitle)
                    .font(font)
                    .foregroundStyle(.primary)
                    .lineLimit(1)
                    .truncationMode(.tail)
                Image(systemName: "chevron.up.chevron.down")
                    .font(.caption2.weight(.semibold))
                    .foregroundStyle(.secondary)
                    .frame(width: 16, height: 20)
                    .background(.fill.tertiary, in: .rect(cornerRadius: 5))
            }
            .contentShape(.rect)
        }
        .menuStyle(.button)
        .buttonStyle(.plain)
        .menuIndicator(.hidden)
        .accessibilityLabel(title)
        .accessibilityValue(valueTitle)
    }
}

import SwiftUI

/// A problem shown where it happened, with an optional action: a triangle, the words, and a button.
/// At accessibility text sizes the button goes under the words.
struct ErrorBanner: View {
    let title: String?
    let message: String
    var actionTitle: String?
    var action: (() -> Void)?
    var actionIdentifier: String?
    var onDismiss: (() -> Void)?
    /// A spinner in place of the triangle, for a problem that is being worked on.
    var inProgress = false
    @Environment(\.dynamicTypeSize) private var typeSize

    init(
        _ title: String? = nil, message: String, inProgress: Bool = false,
        actionTitle: String? = nil, actionIdentifier: String? = nil, action: (() -> Void)? = nil,
        onDismiss: (() -> Void)? = nil
    ) {
        self.title = title
        self.message = message
        self.inProgress = inProgress
        self.actionTitle = actionTitle
        self.actionIdentifier = actionIdentifier
        self.action = action
        self.onDismiss = onDismiss
    }

    var body: some View {
        let layout = typeSize.isAccessibilitySize
            ? AnyLayout(VStackLayout(alignment: .leading, spacing: 10))
            : AnyLayout(HStackLayout(alignment: .center, spacing: 12))
        layout {
            Label {
                VStack(alignment: .leading, spacing: 2) {
                    if let title { Text(title).font(.subheadline.weight(.semibold)) }
                    Text(message).font(.subheadline).foregroundStyle(title == nil ? .primary : .secondary)
                }
                .fixedSize(horizontal: false, vertical: true)
            } icon: {
                if inProgress {
                    ProgressView().controlSize(.small)
                } else {
                    Image(systemName: "exclamationmark.triangle.fill")
                        .foregroundStyle(.orange)
                        .accessibilityHidden(true)
                }
            }
            // The words stay in one column beside the symbol, also at accessibility sizes.
            .labelStyle(TightLabelStyle(spacing: 10))
            if !typeSize.isAccessibilitySize { Spacer(minLength: 0) }
            HStack(spacing: 8) {
                if let actionTitle, let action {
                    Button(actionTitle, action: action)
                        .buttonStyle(.bordered)
                        .accessibilityIdentifier(actionIdentifier ?? "")
                }
                if let onDismiss {
                    Button("Dismiss", systemImage: "xmark", action: onDismiss)
                        .labelStyle(.iconOnly)
                        .buttonStyle(.borderless)
                        .foregroundStyle(.secondary)
                        .frame(minWidth: 44, minHeight: 44)
                        .contentShape(.rect)
                }
            }
        }
        .padding(.leading, 12)
        .padding(.trailing, onDismiss == nil ? 12 : 4)
        .padding(.vertical, 8)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Color.orange.opacity(0.12), in: .rect(cornerRadius: 14))
    }
}

/// A short secondary line with a symbol in front, for a problem under a control or in a row.
struct ProblemLine: View {
    let text: String
    var systemImage = "exclamationmark.triangle.fill"
    var color: Color = .orange

    var body: some View {
        Label {
            Text(text).foregroundStyle(Color.secondary)
        } icon: {
            Image(systemName: systemImage).foregroundStyle(color)
        }
        // Tight, not the list's icon column (which leaves a wide gap inside a row).
        .labelStyle(TightLabelStyle())
    }
}

struct TightLabelStyle: LabelStyle {
    var spacing: CGFloat = 6

    func makeBody(configuration: Configuration) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: spacing) {
            configuration.icon
            configuration.title
        }
        .accessibilityElement(children: .combine)
    }
}

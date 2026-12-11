import SwiftUI
import TetherTheme

/// The field that filters a list in the inspector, drawn like the sidebar's filter field: a
/// 28-point capsule in the theme's control fill with a filter glyph, a plain text field, a clear
/// button while there is text, and an optional accessory (a pop-up button or a small icon
/// button) at its trailing end. Escape clears the text.
struct InspectorFilterField<Accessory: View>: View {
    static var height: CGFloat { 28 }

    let prompt: String
    @Binding var text: String
    @ViewBuilder var accessory: Accessory
    @FocusState private var isFocused: Bool

    init(_ prompt: String = "Filter", text: Binding<String>, @ViewBuilder accessory: () -> Accessory) {
        self.prompt = prompt
        _text = text
        self.accessory = accessory()
    }

    var body: some View {
        HStack(spacing: 6) {
            Image(systemName: "line.3.horizontal.decrease")
                .font(.system(size: 12, weight: .medium))
                .foregroundStyle(.theme.secondaryText)
                .accessibilityHidden(true)
            TextField(prompt, text: $text)
                .textFieldStyle(.plain)
                .focused($isFocused)
                .onExitCommand {
                    text = ""
                    isFocused = false
                }
            if !text.isEmpty {
                Button {
                    text = ""
                } label: {
                    Image(systemName: "xmark.circle.fill")
                }
                .buttonStyle(.plain)
                .foregroundStyle(.theme.secondaryText)
                .help("Clear the filter")
                .accessibilityLabel("Clear Filter")
            }
            accessory
        }
        .padding(.leading, 10)
        .padding(.trailing, 8)
        .frame(height: Self.height)
        .frame(minWidth: 80)
        .background(.theme.controlFill, in: .capsule)
    }
}

extension InspectorFilterField where Accessory == EmptyView {
    init(_ prompt: String = "Filter", text: Binding<String>) {
        self.init(prompt, text: text) { EmptyView() }
    }
}

extension View {
    /// Icon buttons in a header or bottom bar of the inspector: borderless, in the theme's
    /// secondary text colour instead of the window's accent tint, so a row of them stays calm.
    /// The accent is kept for a toggle that is on (`inspectorToggleTint(isOn:)`) and for
    /// prominent buttons.
    func inspectorIconButtons() -> some View {
        labelStyle(.iconOnly)
            .buttonStyle(.borderless)
            .tint(ThemeStyle(.secondaryText))
            .foregroundStyle(.theme.secondaryText)
    }

    /// A toggle among `inspectorIconButtons()`: the accent while it is on, neutral while off.
    func inspectorToggleTint(isOn: Bool) -> some View {
        let style = ThemeStyle(isOn ? .accent : .secondaryText)
        return tint(style).foregroundStyle(style)
    }
}

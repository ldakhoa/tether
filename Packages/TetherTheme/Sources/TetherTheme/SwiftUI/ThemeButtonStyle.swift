import SwiftUI

/// A filled button in the theme accent with `onAccent` text. Use it instead of `.borderedProminent`
/// with palette themes: the system style always draws white text, which fails on light accents
/// (Rosé Pine, Catppuccin dark, Ayu). With the System theme it is `.borderedProminent`.
public struct ThemeProminentButtonStyle: PrimitiveButtonStyle {
    public init() {}

    public func makeBody(configuration: Configuration) -> some View {
        ThemeProminentButton(configuration: configuration)
    }
}

private struct ThemeProminentButton: View {
    let configuration: PrimitiveButtonStyleConfiguration
    @Environment(\.theme) private var theme

    var body: some View {
        if theme.isSystem {
            Button(role: configuration.role, action: configuration.trigger) { configuration.label }
                .buttonStyle(.borderedProminent)
        } else {
            Button(role: configuration.role, action: configuration.trigger) { configuration.label }
                .buttonStyle(FilledStyle(fill: theme.color(.accent), text: theme.color(.onAccent)))
        }
    }
}

private struct FilledStyle: ButtonStyle {
    let fill: Color
    let text: Color
    @Environment(\.isEnabled) private var isEnabled

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .foregroundStyle(text)
            .padding(.horizontal, 12)
            .padding(.vertical, 5)
            .background(fill, in: .capsule)
            .overlay { Capsule().fill(.black.opacity(configuration.isPressed ? 0.15 : 0)) }
            .opacity(isEnabled ? 1 : 0.45)
            .contentShape(.capsule)
    }
}

extension PrimitiveButtonStyle where Self == ThemeProminentButtonStyle {
    /// `.buttonStyle(.themeProminent)`: accent fill with `onAccent` text.
    public static var themeProminent: ThemeProminentButtonStyle { ThemeProminentButtonStyle() }
}

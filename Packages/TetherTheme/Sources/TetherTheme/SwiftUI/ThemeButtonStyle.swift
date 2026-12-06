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
    @Environment(\.controlSize) private var controlSize

    func makeBody(configuration: Configuration) -> some View {
        let padding = Self.padding(for: controlSize)
        Group {
            if controlSize == .extraLarge {
                configuration.label.font(.title3)
            } else {
                configuration.label
            }
        }
        .foregroundStyle(text)
        .padding(.horizontal, padding.width)
        .padding(.vertical, padding.height)
        .background(fill, in: .capsule)
        .overlay { Capsule().fill(.black.opacity(configuration.isPressed ? 0.15 : 0)) }
        .opacity(isEnabled ? 1 : 0.45)
        .contentShape(.capsule)
    }

    /// Grows with the large sizes, as `.borderedProminent` does; the smaller sizes keep one size.
    static func padding(for controlSize: ControlSize) -> CGSize {
        switch controlSize {
        case .large: CGSize(width: 14, height: 7)
        case .extraLarge: CGSize(width: 18, height: 9)
        default: CGSize(width: 12, height: 5)
        }
    }
}

extension PrimitiveButtonStyle where Self == ThemeProminentButtonStyle {
    /// `.buttonStyle(.themeProminent)`: accent fill with `onAccent` text.
    public static var themeProminent: ThemeProminentButtonStyle { ThemeProminentButtonStyle() }
}

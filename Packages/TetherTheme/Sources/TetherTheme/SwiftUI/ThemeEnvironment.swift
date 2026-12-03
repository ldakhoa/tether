import AppKit
import SwiftUI

extension EnvironmentValues {
    /// The theme in the appearance of the view's window. `.tetherTheme(_:)` sets it; without it,
    /// views get the System theme, which draws with macOS's own colours.
    @Entry public var theme: ResolvedTheme = .standard
}

extension ThemeColorValue {
    public var color: Color {
        switch self {
        case .rgb(let rgb): Color(rgb)
        case .system(.clear): .clear
        case .system(let system): Color(nsColor: system.nsColor)
        }
    }

    public var nsColor: NSColor {
        switch self {
        case .rgb(let rgb): NSColor(rgb)
        case .system(let system): system.nsColor
        }
    }
}

extension SystemColor {
    public var nsColor: NSColor {
        switch self {
        case .windowBackground: .windowBackgroundColor
        case .underPageBackground: .underPageBackgroundColor
        case .controlBackground: .controlBackgroundColor
        case .label: .labelColor
        case .secondaryLabel: .secondaryLabelColor
        case .tertiaryLabel: .tertiaryLabelColor
        case .separator: .separatorColor
        case .grid: .gridColor
        case .appAccent: NSColor(named: "AccentColor") ?? .controlAccentColor
        case .white: .white
        case .unemphasizedSelection: .unemphasizedSelectedContentBackgroundColor
        case .secondaryFill: .secondarySystemFill
        case .tertiaryFill: .tertiarySystemFill
        case .quaternaryFill: .quaternarySystemFill
        case .green: .systemGreen
        case .orange: .systemOrange
        case .red: .systemRed
        case .clear: .clear
        }
    }
}

extension ResolvedTheme {
    /// The token as a SwiftUI colour.
    public func color(_ token: ThemeToken) -> Color {
        tokens[token].color
    }

    /// The token as an AppKit colour, for `NSView`s and layers.
    public func nsColor(_ token: ThemeToken) -> NSColor {
        tokens[token].nsColor
    }

    /// The color scheme SwiftUI should use for this theme.
    public var colorScheme: ColorScheme {
        scheme == .dark ? .dark : .light
    }

    /// The AppKit appearance matching this theme's scheme.
    public var nsAppearance: NSAppearance? {
        NSAppearance(named: scheme == .dark ? .darkAqua : .aqua)
    }
}

extension Color {
    public init(_ rgb: SRGBColor) {
        self.init(.sRGB, red: rgb.red, green: rgb.green, blue: rgb.blue, opacity: rgb.alpha)
    }
}

extension NSColor {
    public convenience init(_ rgb: SRGBColor) {
        self.init(srgbRed: rgb.red, green: rgb.green, blue: rgb.blue, alpha: rgb.alpha)
    }
}

extension ThemeScheme {
    public init(_ colorScheme: ColorScheme) {
        self = colorScheme == .dark ? .dark : .light
    }

    public var colorScheme: ColorScheme {
        self == .dark ? .dark : .light
    }
}

// MARK: - ShapeStyle

/// A theme token as a `ShapeStyle`, resolved from the environment's theme when drawn:
/// `.foregroundStyle(.theme.secondaryText)`, `.background(.theme.elevatedBackground)`.
public struct ThemeStyle: ShapeStyle {
    public let token: ThemeToken

    public init(_ token: ThemeToken) {
        self.token = token
    }

    public func resolve(in environment: EnvironmentValues) -> Color {
        environment.theme.color(token)
    }
}

/// The namespace behind `.theme.<token>`.
public struct ThemeStyles: Sendable {
    public var windowBackground: ThemeStyle { ThemeStyle(.windowBackground) }
    public var sidebarBackground: ThemeStyle { ThemeStyle(.sidebarBackground) }
    public var elevatedBackground: ThemeStyle { ThemeStyle(.elevatedBackground) }
    public var canvasBackground: ThemeStyle { ThemeStyle(.canvasBackground) }
    public var primaryText: ThemeStyle { ThemeStyle(.primaryText) }
    public var secondaryText: ThemeStyle { ThemeStyle(.secondaryText) }
    public var tertiaryText: ThemeStyle { ThemeStyle(.tertiaryText) }
    public var separator: ThemeStyle { ThemeStyle(.separator) }
    public var strongSeparator: ThemeStyle { ThemeStyle(.strongSeparator) }
    public var accent: ThemeStyle { ThemeStyle(.accent) }
    public var accentText: ThemeStyle { ThemeStyle(.accentText) }
    public var onAccent: ThemeStyle { ThemeStyle(.onAccent) }
    public var selection: ThemeStyle { ThemeStyle(.selection) }
    public var controlFill: ThemeStyle { ThemeStyle(.controlFill) }
    public var hoverFill: ThemeStyle { ThemeStyle(.hoverFill) }
    public var pressedFill: ThemeStyle { ThemeStyle(.pressedFill) }
    public var success: ThemeStyle { ThemeStyle(.success) }
    public var warning: ThemeStyle { ThemeStyle(.warning) }
    public var error: ThemeStyle { ThemeStyle(.error) }

    public subscript(token: ThemeToken) -> ThemeStyle { ThemeStyle(token) }
}

extension ShapeStyle where Self == ThemeStyle {
    /// Theme tokens as styles: `.foregroundStyle(.theme.secondaryText)`.
    public static var theme: ThemeStyles { ThemeStyles() }

    /// A theme token as a style: `.fill(.theme(.accent))`.
    public static func theme(_ token: ThemeToken) -> ThemeStyle { ThemeStyle(token) }
}

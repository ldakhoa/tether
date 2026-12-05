import Foundation

/// The colours a view may ask a theme for. Every theme resolves every token in each appearance
/// it offers; see the package's `README.md` for which SwiftUI/AppKit system colours each one
/// replaces.
public enum ThemeToken: String, CaseIterable, Codable, Sendable, Identifiable {
    // Surfaces
    /// The window's own background: detail panes, inspector, settings.
    case windowBackground
    /// The source list. With translucent themes it tints the glass sidebar instead of hiding it.
    case sidebarBackground
    /// Cards, grouped form rows, popovers: one step "nearer" than the window.
    case elevatedBackground
    /// The area behind the mirrored device, chosen so a black device bezel still reads.
    case canvasBackground

    // Text
    case primaryText
    case secondaryText
    /// Placeholders, disabled labels and other text that may be quieter than secondary.
    case tertiaryText

    // Lines
    /// Hairlines between rows and panes.
    case separator
    /// Borders of controls and cards that must be seen (dashed drop targets, outlined fields).
    case strongSeparator

    // Accent
    /// Accent for icons, toggles, focus rings and filled buttons (non-text UI).
    case accent
    /// The accent when it is used as text or a thin glyph on the window background (links, active labels).
    case accentText
    /// Text and glyphs drawn on top of an `accent` fill.
    case onAccent
    /// Background of a selected row or card; `primaryText` stays legible on it.
    case selection

    // Fills (translucent, so they work on every surface)
    /// Resting fill of bordered controls, chips and wells.
    case controlFill
    /// Pointer-over state for rows and plain buttons.
    case hoverFill
    /// Pressed state for rows and plain buttons.
    case pressedFill

    // Status
    case success
    case warning
    case error

    public var id: String { rawValue }

    public var displayName: String {
        switch self {
        case .windowBackground: "Window Background"
        case .sidebarBackground: "Sidebar Background"
        case .elevatedBackground: "Elevated Background"
        case .canvasBackground: "Canvas Background"
        case .primaryText: "Primary Text"
        case .secondaryText: "Secondary Text"
        case .tertiaryText: "Tertiary Text"
        case .separator: "Separator"
        case .strongSeparator: "Strong Separator"
        case .accent: "Accent"
        case .accentText: "Accent Text"
        case .onAccent: "On Accent"
        case .selection: "Selection"
        case .controlFill: "Control Fill"
        case .hoverFill: "Hover Fill"
        case .pressedFill: "Pressed Fill"
        case .success: "Success"
        case .warning: "Warning"
        case .error: "Error"
        }
    }
}

/// macOS's own dynamic colours, used by the System theme so it changes nothing.
public enum SystemColor: String, Hashable, Sendable {
    case windowBackground
    case underPageBackground
    case controlBackground
    case label
    case secondaryLabel
    case tertiaryLabel
    case separator
    case grid
    /// The accent colour chosen in System Settings. When that is set to Multicolour, macOS gives
    /// the app's own `AccentColor` here, as it does for every app that has one.
    case controlAccent
    case white
    case unemphasizedSelection
    case secondaryFill
    case tertiaryFill
    case quaternaryFill
    case green
    case orange
    case red
    /// Draw nothing: let the system material show through.
    case clear
}

/// A token's value: a fixed sRGB colour from a palette, or a dynamic system colour (System theme).
public enum ThemeColorValue: Hashable, Sendable {
    case rgb(SRGBColor)
    case system(SystemColor)

    /// The fixed colour, or `nil` for dynamic system colours.
    public var rgb: SRGBColor? {
        if case .rgb(let color) = self { color } else { nil }
    }
}

/// One appearance of a theme with every token resolved.
public struct ThemeTokens: Hashable, Sendable {
    private var values: [ThemeToken: ThemeColorValue]

    /// Every token must be present.
    public init(_ values: [ThemeToken: ThemeColorValue]) {
        precondition(Set(values.keys) == Set(ThemeToken.allCases), "ThemeTokens needs a value for every token")
        self.values = values
    }

    public init(rgb values: [ThemeToken: SRGBColor]) {
        self.init(values.mapValues(ThemeColorValue.rgb))
    }

    public subscript(token: ThemeToken) -> ThemeColorValue {
        values[token]!
    }

    /// Fixed colours for palette themes; `nil` for tokens that are dynamic system colours.
    public func rgb(_ token: ThemeToken) -> SRGBColor? {
        values[token]?.rgb
    }
}

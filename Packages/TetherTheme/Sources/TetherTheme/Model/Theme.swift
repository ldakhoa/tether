import Foundation

/// A concrete appearance: what a window actually shows.
public enum ThemeScheme: String, CaseIterable, Codable, Sendable, Identifiable {
    case light
    case dark

    public var id: String { rawValue }

    public var displayName: String {
        switch self {
        case .light: "Light"
        case .dark: "Dark"
        }
    }
}

/// What the user chose in Settings: follow macOS, or force light or dark.
public enum AppearancePreference: String, CaseIterable, Codable, Sendable, Identifiable {
    case system
    case light
    case dark

    public var id: String { rawValue }

    public var displayName: String {
        switch self {
        case .system: "Match System"
        case .light: "Light"
        case .dark: "Dark"
        }
    }

    public var forcedScheme: ThemeScheme? {
        switch self {
        case .system: nil
        case .light: .light
        case .dark: .dark
        }
    }
}

/// The few colours a theme author gives for one appearance. Everything else is derived
/// (`ThemeDeriver`); `overrides` pins individual tokens when the derived value is not wanted.
public struct ThemePalette: Hashable, Sendable {
    public var accent: SRGBColor
    /// The main text colour.
    public var ink: SRGBColor
    /// The window background.
    public var surface: SRGBColor
    public var success: SRGBColor?
    public var warning: SRGBColor?
    public var error: SRGBColor?
    /// Paint the sidebar with a solid colour instead of tinting the translucent system sidebar.
    public var opaqueSidebar: Bool
    /// Tokens the author sets directly. Text, accent and status tokens are still raised to the
    /// contrast targets if they miss them.
    public var overrides: [ThemeToken: SRGBColor]
    /// A name for this variant when it differs from the theme's, e.g. "Dawn" for Rosé Pine's light variant.
    public var variantName: String?

    public init(
        accent: SRGBColor,
        ink: SRGBColor,
        surface: SRGBColor,
        success: SRGBColor? = nil,
        warning: SRGBColor? = nil,
        error: SRGBColor? = nil,
        opaqueSidebar: Bool = false,
        overrides: [ThemeToken: SRGBColor] = [:],
        variantName: String? = nil
    ) {
        self.accent = accent
        self.ink = ink
        self.surface = surface
        self.success = success
        self.warning = warning
        self.error = error
        self.opaqueSidebar = opaqueSidebar
        self.overrides = overrides
        self.variantName = variantName
    }

    /// Which appearance the surface belongs to, judged by OKLCH lightness.
    public var naturalScheme: ThemeScheme {
        surface.oklch.l < 0.6 ? .dark : .light
    }
}

/// A selectable theme: an id, a name, and the appearances it offers.
public struct Theme: Identifiable, Hashable, Sendable {
    public enum Source: String, Hashable, Sendable {
        /// macOS's own colours; the default.
        case system
        case builtIn
        /// Imported by the user.
        case custom
    }

    public let id: String
    public let name: String
    public let source: Source
    public let light: ThemePalette?
    public let dark: ThemePalette?
    /// Words that also find this theme in search, e.g. the variant names.
    public let keywords: [String]

    private let lightTokens: ThemeTokens?
    private let darkTokens: ThemeTokens?

    /// The default theme: macOS's dynamic system colours, in both appearances.
    public static let system = Theme(id: "system", name: "System")

    private init(id: String, name: String) {
        self.id = id
        self.name = name
        source = .system
        light = nil
        dark = nil
        keywords = ["default", "macos"]
        lightTokens = SystemThemeTokens.tokens
        darkTokens = SystemThemeTokens.tokens
    }

    /// A palette theme. At least one of `light` and `dark` must be given.
    public init(
        id: String,
        name: String,
        source: Source = .builtIn,
        light: ThemePalette?,
        dark: ThemePalette?,
        keywords: [String] = []
    ) {
        precondition(light != nil || dark != nil, "A theme needs at least one appearance")
        precondition(source != .system, "Use Theme.system")
        self.id = id
        self.name = name
        self.source = source
        self.light = light
        self.dark = dark
        self.keywords = keywords + [light?.variantName, dark?.variantName].compactMap { $0 }
        lightTokens = light.map { ThemeDeriver.tokens(for: $0, scheme: .light) }
        darkTokens = dark.map { ThemeDeriver.tokens(for: $0, scheme: .dark) }
    }

    public var isSystem: Bool { source == .system }
    public var isCustom: Bool { source == .custom }

    /// The appearances this theme has, light first.
    public var schemes: [ThemeScheme] {
        ThemeScheme.allCases.filter { offers($0) }
    }

    public func offers(_ scheme: ThemeScheme) -> Bool {
        switch scheme {
        case .light: lightTokens != nil
        case .dark: darkTokens != nil
        }
    }

    /// The scheme the window must use when `requested` is not offered (a dark-only theme in a
    /// light system appearance shows dark), otherwise `requested`.
    public func effectiveScheme(for requested: ThemeScheme) -> ThemeScheme {
        offers(requested) ? requested : (schemes.first ?? requested)
    }

    /// `nil` when the theme offers both appearances; otherwise the only one it has.
    public var onlyScheme: ThemeScheme? {
        schemes.count == 1 ? schemes[0] : nil
    }

    public func palette(for scheme: ThemeScheme) -> ThemePalette? {
        switch scheme {
        case .light: light
        case .dark: dark
        }
    }

    /// The theme in `requested`, or in its only appearance if it does not offer `requested`.
    public func resolved(for requested: ThemeScheme) -> ResolvedTheme {
        let scheme = effectiveScheme(for: requested)
        let tokens = (scheme == .light ? lightTokens : darkTokens)!
        let palette = palette(for: scheme)
        return ResolvedTheme(
            themeID: id,
            themeName: name,
            variantName: palette?.variantName,
            scheme: scheme,
            isSystem: isSystem,
            opaqueSidebar: palette?.opaqueSidebar ?? false,
            tokens: tokens
        )
    }

    public static func == (lhs: Theme, rhs: Theme) -> Bool {
        lhs.id == rhs.id && lhs.name == rhs.name && lhs.source == rhs.source && lhs.light == rhs.light && lhs.dark == rhs.dark
    }

    public func hash(into hasher: inout Hasher) {
        hasher.combine(id)
        hasher.combine(light)
        hasher.combine(dark)
    }
}

/// A theme in one appearance, ready to draw with.
public struct ResolvedTheme: Hashable, Sendable {
    public let themeID: String
    public let themeName: String
    public let variantName: String?
    public let scheme: ThemeScheme
    /// The System theme: tokens are dynamic system colours and nothing should be overridden.
    public let isSystem: Bool
    /// The sidebar should be painted solid rather than tinting the system material.
    public let opaqueSidebar: Bool
    public let tokens: ThemeTokens

    public subscript(token: ThemeToken) -> ThemeColorValue {
        tokens[token]
    }

    /// What VoiceOver and the Settings window call this appearance, e.g. "Rosé Pine Dawn".
    public var displayName: String {
        guard let variantName, !themeName.localizedCaseInsensitiveContains(variantName) else { return themeName }
        return "\(themeName) \(variantName)"
    }

    /// The default: the System theme in the light appearance.
    public static let standard = Theme.system.resolved(for: .light)
}

enum SystemThemeTokens {
    static let tokens = ThemeTokens([
        .windowBackground: .system(.windowBackground),
        .sidebarBackground: .system(.clear),
        .elevatedBackground: .system(.controlBackground),
        .canvasBackground: .system(.underPageBackground),
        .primaryText: .system(.label),
        .secondaryText: .system(.secondaryLabel),
        .tertiaryText: .system(.tertiaryLabel),
        .separator: .system(.separator),
        .strongSeparator: .system(.grid),
        .accent: .system(.controlAccent),
        .accentText: .system(.controlAccent),
        .onAccent: .system(.white),
        .selection: .system(.unemphasizedSelection),
        .controlFill: .system(.tertiaryFill),
        .hoverFill: .system(.quaternaryFill),
        .pressedFill: .system(.secondaryFill),
        .success: .system(.green),
        .warning: .system(.orange),
        .error: .system(.red),
    ])
}

extension Theme: CustomStringConvertible {
    public var description: String { id }
}

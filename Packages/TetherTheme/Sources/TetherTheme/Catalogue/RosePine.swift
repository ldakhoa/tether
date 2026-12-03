import Foundation

/// Rosé Pine, built from its public palette specification (rosepinetheme.com/palette) rather than
/// from the extracted catalogue, which only carries two of the three variants.
///
/// The specification's roles map onto tokens directly: `base` is the window, `surface` elevated
/// content, `overlay` separators, `highlightMed` selection and strong borders, `subtle` and `muted`
/// secondary and tertiary text, `love`/`gold`/`foam`/`pine` the status colours, and `rose` the accent.
enum RosePine {
    struct Variant {
        let name: String
        let base, surface, overlay, muted, subtle, text: String
        let love, gold, rose, pine, foam, iris: String
        let highlightLow, highlightMed, highlightHigh: String
    }

    static let main = Variant(
        name: "Main",
        base: "#191724", surface: "#1f1d2e", overlay: "#26233a", muted: "#6e6a86", subtle: "#908caa", text: "#e0def4",
        love: "#eb6f92", gold: "#f6c177", rose: "#ebbcba", pine: "#31748f", foam: "#9ccfd8", iris: "#c4a7e7",
        highlightLow: "#21202e", highlightMed: "#403d52", highlightHigh: "#524f67"
    )

    static let moon = Variant(
        name: "Moon",
        base: "#232136", surface: "#2a273f", overlay: "#393552", muted: "#6e6a86", subtle: "#908caa", text: "#e0def4",
        love: "#eb6f92", gold: "#f6c177", rose: "#ea9a97", pine: "#3e8fb0", foam: "#9ccfd8", iris: "#c4a7e7",
        highlightLow: "#2a283e", highlightMed: "#44415a", highlightHigh: "#56526e"
    )

    static let dawn = Variant(
        name: "Dawn",
        base: "#faf4ed", surface: "#fffaf3", overlay: "#f2e9e1", muted: "#9893a5", subtle: "#797593", text: "#575279",
        love: "#b4637a", gold: "#ea9d34", rose: "#d7827e", pine: "#286983", foam: "#56949f", iris: "#907aa9",
        highlightLow: "#f4ede8", highlightMed: "#dfdad9", highlightHigh: "#cecacd"
    )

    static func palette(_ v: Variant, isDark: Bool) -> ThemePalette {
        func c(_ hex: String) -> SRGBColor { SRGBColor(hex: hex)! }
        return ThemePalette(
            accent: c(v.rose),
            ink: c(v.text),
            surface: c(v.base),
            // Rosé Pine has no green; the specification suggests foam/pine for positive states.
            success: c(isDark ? v.foam : v.pine),
            warning: c(v.gold),
            error: c(v.love),
            overrides: [
                .elevatedBackground: c(v.surface),
                .secondaryText: c(v.subtle),
                .tertiaryText: c(v.muted),
                .separator: c(isDark ? v.overlay : v.highlightMed),
                .strongSeparator: c(isDark ? v.highlightHigh : v.highlightHigh),
                .selection: c(v.highlightMed),
            ],
            variantName: v.name
        )
    }

    /// "Rosé Pine": Main when dark, Dawn when light. "Rosé Pine Moon": Moon when dark, Dawn when light.
    /// That is how the official ports pair them, and it makes all three variants selectable.
    static let themes: [Theme] = [
        Theme(id: "rose-pine", name: "Rosé Pine", light: palette(dawn, isDark: false), dark: palette(main, isDark: true), keywords: ["rose pine"]),
        Theme(id: "rose-pine-moon", name: "Rosé Pine Moon", light: palette(dawn, isDark: false), dark: palette(moon, isDark: true), keywords: ["rose pine"]),
    ]
}

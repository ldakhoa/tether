import Foundation

/// Contrast targets (WCAG 2 contrast ratio) that every derived palette meets.
///
/// - `primaryText` ≥ 7:1 (WCAG 1.4.6 AAA) against the window, sidebar and elevated backgrounds, so
///   that secondary text has room to be quieter and still pass AA; ≥ 4.5:1 against `selection`
///   and against the window with each translucent fill painted on it. A palette whose ink is
///   below 7:1 gets its ink's lightness moved (hue kept) until it reaches it.
/// - Other text (`secondaryText`, `accentText`) ≥ 4.5:1 — WCAG 1.4.3 AA for body text —
///   against the window, sidebar and elevated backgrounds.
/// - `onAccent` ≥ 4.5:1 against `accent` (labels of filled buttons).
/// - `tertiaryText` ≥ 3:1 (placeholders and disabled text; WCAG exempts disabled text, but 3:1
///   keeps hints readable).
/// - Non-text UI (`accent`, `success`, `warning`, `error`) ≥ 3:1 — WCAG 1.4.11 — against the
///   window, sidebar and elevated backgrounds.
/// - Separators and fills are decorative and have no target; they are fixed steps in OKLCH lightness.
public enum ContrastTargets {
    public static let primaryText = 7.0
    public static let text = 4.5
    public static let tertiaryText = 3.0
    public static let nonText = 3.0
    public static let onAccent = 4.5
}

/// Turns a `ThemePalette` (accent, ink, surface, optional status colours) into a full `ThemeTokens`.
///
/// All lightness steps are in OKLCH so they look the same size for every hue; hue and chroma of the
/// palette's colours are kept and only lightness moves when a colour has to be adjusted to reach a
/// contrast target (`ContrastTargets`).
public enum ThemeDeriver {
    public static func tokens(for palette: ThemePalette, scheme: ThemeScheme) -> ThemeTokens {
        let isDark = scheme == .dark
        let overrides = palette.overrides
        let window = palette.surface.withAlpha(1)
        let ink = palette.ink.withAlpha(1)
        let surfaceL = window.oklch.l

        // Surfaces. Dark themes: the sidebar recedes (darker) and elevated content comes forward
        // (lighter). Light themes: the sidebar is a shade darker and elevated content a shade lighter,
        // falling back to a darker shade when the window is already white.
        let sidebar = overrides[.sidebarBackground] ?? {
            // Near black there is no darker shade to recede into, so the sidebar steps up instead.
            // OKLCH lightness compresses near black, so steps there are larger.
            if isDark {
                return surfaceL > 0.17 ? window.shiftingLightness(by: -0.025) : window.withLightness(max(surfaceL + 0.07, 0.17))
            }
            return window.shiftingLightness(by: -0.03, chromaScale: 1.1)
        }()
        let elevated = overrides[.elevatedBackground] ?? {
            if isDark { return window.withLightness(surfaceL > 0.17 ? surfaceL + 0.045 : max(surfaceL + 0.09, 0.2)) }
            return surfaceL < 0.985 ? window.shiftingLightness(by: min(0.025, 1 - surfaceL)) : window.shiftingLightness(by: -0.02)
        }()
        let canvas = overrides[.canvasBackground] ?? {
            if isDark {
                return surfaceL > 0.2 ? window.shiftingLightness(by: -0.05) : window.withLightness(max(surfaceL + 0.11, 0.23))
            }
            return window.shiftingLightness(by: -0.07, chromaScale: 1.2)
        }()
        let surfaces = [window, sidebar, elevated]

        // Text.
        let primary = ensureContrast(overrides[.primaryText] ?? ink, against: surfaces, minimum: ContrastTargets.primaryText)
        let secondary = ensureContrast(
            overrides[.secondaryText] ?? primary.mixed(with: window, amount: isDark ? 0.36 : 0.32),
            against: surfaces, minimum: ContrastTargets.text
        )
        let tertiary = ensureContrast(
            overrides[.tertiaryText] ?? primary.mixed(with: window, amount: isDark ? 0.55 : 0.52),
            against: surfaces, minimum: ContrastTargets.tertiaryText
        )

        // Lines: steps from the window toward the text colour.
        let separator = overrides[.separator] ?? window.mixed(with: primary, amount: isDark ? 0.14 : 0.12)
        let strongSeparator = overrides[.strongSeparator] ?? window.mixed(with: primary, amount: isDark ? 0.30 : 0.28)

        // Accent, then the text on it. If neither white nor a dark ink reaches 4.5:1 on the accent,
        // the accent moves away from the window (darker in light themes, lighter in dark ones) until
        // the better of the two does.
        var accent = ensureContrast(overrides[.accent] ?? palette.accent.withAlpha(1), against: surfaces, minimum: ContrastTargets.nonText)
        let (fixedAccent, onAccent) = accentAndLabel(accent: accent, isDark: isDark, override: overrides[.onAccent])
        accent = fixedAccent
        let accentText = ensureContrast(overrides[.accentText] ?? accent, against: surfaces, minimum: ContrastTargets.text)

        // Selection: the accent washed into the window, weakened if primary text would suffer.
        var selection = overrides[.selection] ?? window.mixed(with: accent, amount: isDark ? 0.26 : 0.18)
        if overrides[.selection] == nil {
            var amount = isDark ? 0.26 : 0.18
            while primary.contrastRatio(with: selection) < ContrastTargets.text, amount > 0.04 {
                amount -= 0.02
                selection = window.mixed(with: accent, amount: amount)
            }
        }

        // Fills: translucent ink, like the system fills, so they sit on any surface.
        let controlFill = overrides[.controlFill] ?? primary.withAlpha(isDark ? 0.12 : 0.08)
        let hoverFill = overrides[.hoverFill] ?? primary.withAlpha(isDark ? 0.08 : 0.05)
        let pressedFill = overrides[.pressedFill] ?? primary.withAlpha(isDark ? 0.18 : 0.13)

        // Status.
        let success = ensureContrast(
            overrides[.success] ?? palette.success ?? defaultStatus(hue: 150, isDark: isDark),
            against: surfaces, minimum: ContrastTargets.nonText
        )
        let warning = ensureContrast(
            overrides[.warning] ?? palette.warning ?? defaultStatus(hue: 70, isDark: isDark),
            against: surfaces, minimum: ContrastTargets.nonText
        )
        let error = ensureContrast(
            overrides[.error] ?? palette.error ?? defaultStatus(hue: 25, isDark: isDark),
            against: surfaces, minimum: ContrastTargets.nonText
        )

        return ThemeTokens(rgb: [
            .windowBackground: window,
            .sidebarBackground: sidebar,
            .elevatedBackground: elevated,
            .canvasBackground: canvas,
            .primaryText: primary,
            .secondaryText: secondary,
            .tertiaryText: tertiary,
            .separator: separator,
            .strongSeparator: strongSeparator,
            .accent: accent,
            .accentText: accentText,
            .onAccent: onAccent,
            .selection: selection,
            .controlFill: controlFill,
            .hoverFill: hoverFill,
            .pressedFill: pressedFill,
            .success: success,
            .warning: warning,
            .error: error,
        ])
    }

    /// The smallest OKLCH lightness change to `color` (hue kept) that gives at least `minimum`
    /// contrast against every one of `backgrounds`. Moves away from the backgrounds; if that cannot
    /// reach the target it tries the other way, and failing both returns the best it found.
    public static func ensureContrast(_ color: SRGBColor, against backgrounds: [SRGBColor], minimum: Double) -> SRGBColor {
        func worst(_ candidate: SRGBColor) -> Double {
            backgrounds.map { candidate.contrastRatio(with: $0) }.min() ?? 21
        }
        if worst(color) >= minimum { return color }

        let start = color.oklch.l
        let meanLuminance = backgrounds.map(\.relativeLuminance).reduce(0, +) / Double(max(backgrounds.count, 1))
        let preferLighter = meanLuminance < 0.18
        var best = color
        for lighter in [preferLighter, !preferLighter] {
            let end = lighter ? 1.0 : 0.0
            let extreme = color.withLightness(end)
            if worst(extreme) < minimum {
                if worst(extreme) > worst(best) { best = extreme }
                continue
            }
            var near = start
            var far = end
            for _ in 0..<28 {
                let mid = (near + far) / 2
                if worst(color.withLightness(mid)) >= minimum { far = mid } else { near = mid }
            }
            return color.withLightness(far)
        }
        return best
    }

    private static func accentAndLabel(accent: SRGBColor, isDark: Bool, override: SRGBColor?) -> (SRGBColor, SRGBColor) {
        let white = SRGBColor(white: 1)
        let dark = accent.withLightness(0.18).shiftingLightness(by: 0, chromaScale: 0.6)
        if let override {
            return (ensureContrast(accent, against: [override], minimum: ContrastTargets.onAccent), override)
        }
        let best = accent.contrastRatio(with: white) >= accent.contrastRatio(with: dark) ? white : dark
        if accent.contrastRatio(with: best) >= ContrastTargets.onAccent {
            return (accent, best)
        }
        // Move the accent away from the window, which also keeps it clear of the window.
        let label = isDark ? dark : white
        return (ensureContrast(accent, against: [label], minimum: ContrastTargets.onAccent), label)
    }

    /// A status colour for palettes that do not name one: OKLCH at the given hue, chroma 0.15.
    private static func defaultStatus(hue: Double, isDark: Bool) -> SRGBColor {
        OKLCH(l: isDark ? 0.75 : 0.58, c: 0.15, h: hue).rgb()
    }
}

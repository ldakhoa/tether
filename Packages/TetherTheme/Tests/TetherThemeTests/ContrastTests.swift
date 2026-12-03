import Testing
@testable import TetherTheme

@Suite struct ContrastTests {
    static let paletteThemes = Theme.builtIn.filter { !$0.isSystem }

    @Test(arguments: paletteThemes)
    func everyBuiltInThemeMeetsTheTargets(theme: Theme) throws {
        for scheme in theme.schemes {
            let t = theme.resolved(for: scheme).tokens
            func rgb(_ token: ThemeToken) -> SRGBColor { t.rgb(token)! }
            func check(_ fg: ThemeToken, on bg: ThemeToken, _ minimum: Double) {
                let ratio = rgb(fg).contrastRatio(with: rgb(bg))
                #expect(ratio >= minimum - 0.005, "\(theme.id) \(scheme): \(fg) on \(bg) is \(ratio)")
            }
            for surface in [ThemeToken.windowBackground, .sidebarBackground, .elevatedBackground] {
                check(.primaryText, on: surface, ContrastTargets.primaryText)
                check(.secondaryText, on: surface, ContrastTargets.text)
                check(.accentText, on: surface, ContrastTargets.text)
                check(.tertiaryText, on: surface, ContrastTargets.tertiaryText)
                for token in [ThemeToken.accent, .success, .warning, .error] {
                    check(token, on: surface, ContrastTargets.nonText)
                }
            }
            check(.primaryText, on: .selection, ContrastTargets.text)
            check(.onAccent, on: .accent, ContrastTargets.onAccent)
            for fill in [ThemeToken.controlFill, .hoverFill, .pressedFill] {
                let background = rgb(fill).composited(over: rgb(.windowBackground))
                let ratio = rgb(.primaryText).contrastRatio(with: background)
                #expect(ratio >= ContrastTargets.text, "\(theme.id) \(scheme): text on \(fill) is \(ratio)")
            }
        }
    }

    @Test func colourMath() throws {
        let white = SRGBColor(white: 1)
        let black = SRGBColor(white: 0)
        #expect(abs(white.contrastRatio(with: black) - 21) < 0.001)
        #expect(SRGBColor(hex: "#3e8fb0")?.hex == "#3e8fb0")
        #expect(SRGBColor(hex: "abc")?.hex == "#aabbcc")
        #expect(SRGBColor(hex: "#12345680")?.isOpaque == false)
        #expect(SRGBColor(hex: "#12345") == nil)
        #expect(SRGBColor(hex: "#gggggg") == nil)
        let color = try #require(SRGBColor(hex: "#eb6f92"))
        #expect(color.oklch.rgb().hex == color.hex)
        // White in OKLCH is L = 1, C = 0.
        #expect(abs(white.oklch.l - 1) < 0.001)
        #expect(white.oklch.c < 0.001)
    }

    @Test func ensureContrastKeepsHueAndReachesTarget() throws {
        let surface = try #require(SRGBColor(hex: "#fdf6e3"))
        let accent = try #require(SRGBColor(hex: "#b58900"))
        let fixed = ThemeDeriver.ensureContrast(accent, against: [surface], minimum: 4.5)
        #expect(fixed.contrastRatio(with: surface) >= 4.5)
        #expect(abs(fixed.oklch.h - accent.oklch.h) < 3)
        // Already passing colours are returned unchanged.
        #expect(ThemeDeriver.ensureContrast(SRGBColor(white: 0), against: [surface], minimum: 4.5) == SRGBColor(white: 0))
    }
}

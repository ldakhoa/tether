import SwiftUI
import Testing
@testable import TetherTheme

@Suite struct CatalogueTests {
    @Test func catalogueHasEveryPaletteOnce() {
        let ids = Theme.builtIn.map(\.id)
        #expect(Set(ids).count == ids.count)
        #expect(ids.first == "system")
        // 27 palettes from the catalogue (Codex has no colours, Rosé Pine is rebuilt) + System + 2 Rosé Pine.
        #expect(Theme.paletteCatalogue.count == 27)
        #expect(Theme.builtIn.count == 30)
        for id in ["catppuccin", "dracula", "everforest", "github", "gruvbox", "nord", "one", "solarized", "tokyo-night", "xcode", "rose-pine", "rose-pine-moon"] {
            #expect(Theme.builtIn(id: id) != nil, "missing \(id)")
        }
        #expect(Theme.builtIn(id: "codex") == nil)
    }

    @Test(arguments: Theme.builtIn)
    func everyThemeResolvesInEachAppearanceItOffers(theme: Theme) {
        #expect(!theme.schemes.isEmpty)
        for scheme in theme.schemes {
            let resolved = theme.resolved(for: scheme)
            #expect(resolved.scheme == scheme)
            for token in ThemeToken.allCases {
                if theme.isSystem {
                    #expect(resolved.tokens[token].rgb == nil)
                } else {
                    #expect(resolved.tokens.rgb(token) != nil, "\(theme.id) \(scheme) \(token)")
                }
            }
        }
        // An appearance the theme lacks falls back to the one it has.
        for scheme in ThemeScheme.allCases where !theme.offers(scheme) {
            #expect(theme.resolved(for: scheme).scheme == theme.onlyScheme)
        }
    }

    /// The System theme has no accent of its own: it follows the colour chosen in System Settings.
    @Test func theSystemThemeTakesItsAccentFromTheMac() {
        for scheme in ThemeScheme.allCases {
            let tokens = Theme.system.resolved(for: scheme).tokens
            #expect(tokens[.accent] == .system(.controlAccent))
            #expect(tokens[.accentText] == .system(.controlAccent))
        }
        #expect(SystemColor.controlAccent.nsColor == NSColor.controlAccentColor)
    }

    @Test func roséPineHasAllThreeOfficialVariants() throws {
        let main = try #require(Theme.builtIn(id: "rose-pine"))
        let moon = try #require(Theme.builtIn(id: "rose-pine-moon"))
        #expect(main.dark?.variantName == "Main")
        #expect(main.dark?.surface.hex == "#191724")
        #expect(moon.dark?.variantName == "Moon")
        #expect(moon.dark?.surface.hex == "#232136")
        #expect(main.light?.variantName == "Dawn")
        #expect(main.light?.surface.hex == "#faf4ed")
        #expect(main.resolved(for: .light).displayName == "Rosé Pine Dawn")
        #expect(moon.resolved(for: .dark).displayName == "Rosé Pine Moon")
    }

    @Test func singleAppearancePalettesStayInTheirAppearance() throws {
        let dracula = try #require(Theme.builtIn(id: "dracula"))
        #expect(dracula.schemes == [.dark])
        let proof = try #require(Theme.builtIn(id: "proof"))
        #expect(proof.schemes == [.light])
    }

    @Test func diffColoursOnlyBecomeStatusWhenTheyLookLikeIt() throws {
        // Gruvbox uses its text colour for added lines; it must not become "success".
        let gruvbox = try #require(Theme.builtIn(id: "gruvbox"))
        #expect(gruvbox.dark?.success == nil)
        #expect(gruvbox.dark?.error?.hex == "#cc241d")
    }

    @Test func shapeStyleAccessorsCompile() {
        let _: ThemeStyle = .theme.secondaryText
        let _: ThemeStyle = .theme(.accent)
        _ = Text("x").foregroundStyle(.theme.secondaryText)
        _ = Rectangle().fill(.theme.canvasBackground)
    }
}

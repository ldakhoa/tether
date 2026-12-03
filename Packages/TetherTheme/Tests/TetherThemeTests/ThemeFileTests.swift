import Foundation
import Testing
@testable import TetherTheme

@Suite struct ThemeFileTests {
    func decode(_ json: String, name: String? = nil) throws(ThemeImportError) -> Theme {
        try ThemeFile.decode(Data(json.utf8), suggestedName: name)
    }

    let valid = """
    {"format": "tether-theme", "version": 1, "name": "Harbour",
     "light": {"accent": "#1d6fb8", "ink": "#1c2430", "surface": "#f6f8fa"},
     "dark": {"accent": "#6cb6ff", "ink": "#e6edf3", "surface": "#0f1720", "success": "#3fb950",
              "opaqueSidebar": true, "variantName": "Night", "tokens": {"selection": "#203040"}}}
    """

    @Test func decodesAValidFile() throws {
        let theme = try decode(valid)
        #expect(theme.id == "harbour")
        #expect(theme.name == "Harbour")
        #expect(theme.isCustom)
        #expect(theme.schemes == [.light, .dark])
        #expect(theme.dark?.opaqueSidebar == true)
        #expect(theme.dark?.overrides[.selection]?.hex == "#203040")
        #expect(theme.resolved(for: .dark).tokens.rgb(.selection)?.hex == "#203040")
    }

    @Test(arguments: [
        ("not json", ThemeImportError.notJSON),
        ("[1, 2]", .notATheme),
        (##"{"format": "something-else", "version": 1}"##, .notATheme),
        (##"{"foo": 1}"##, .notATheme),
        (##"{"format": "tether-theme", "version": 2, "name": "X"}"##, .unsupportedVersion(2)),
        (##"{"format": "tether-theme", "name": "X"}"##, .missingValue(path: "version")),
        (##"{"format": "tether-theme", "version": 1, "light": {"accent": "#000000", "ink": "#000000", "surface": "#ffffff"}}"##, .missingValue(path: "name")),
        (##"{"format": "tether-theme", "version": 1, "name": "X"}"##, .noAppearances),
        (##"{"format": "tether-theme", "version": 1, "name": "X", "light": {"ink": "#000000", "surface": "#ffffff"}}"##, .missingValue(path: "light.accent")),
        (##"{"format": "tether-theme", "version": 1, "name": "X", "light": {"accent": "blue", "ink": "#000000", "surface": "#ffffff"}}"##, .invalidColor(path: "light.accent", value: "blue")),
        (##"{"format": "tether-theme", "version": 1, "name": "X", "light": {"accent": "#0000ff80", "ink": "#000000", "surface": "#ffffff"}}"##, .translucentColor(path: "light.accent")),
        (##"{"format": "tether-theme", "version": 1, "name": "X", "dark": {"accent": "#0000ff", "ink": "#000000", "surface": "#ffffff"}}"##, .wrongAppearance(path: "dark.surface", scheme: .dark)),
        (##"{"format": "tether-theme", "version": 1, "name": "X", "light": {"accent": "#0000ff", "ink": "#dddddd", "surface": "#ffffff", "tokens": {"glow": "#ffffff"}}}"##, .lowInkContrast(path: "light", ratio: SRGBColor(hex: "#dddddd")!.contrastRatio(with: SRGBColor(white: 1)))),
        (##"{"format": "tether-theme", "version": 1, "name": "X", "light": {"accent": "#0000ff", "ink": "#000000", "surface": "#ffffff", "tokens": {"glow": "#ffffff"}}}"##, .unknownToken(path: "light.tokens", name: "glow")),
        (##"{"format": "tether-theme", "version": 1, "name": "X", "id": "Bad Id", "light": {"accent": "#0000ff", "ink": "#000000", "surface": "#ffffff"}}"##, .invalidValue(path: "id", expected: "1–64 lowercase letters, digits and hyphens")),
        (##"{"format": "tether-theme", "version": 1, "name": "X", "light": {"accent": "#0000ff", "ink": "#000000", "surface": "#ffffff", "opaqueSidebar": "yes"}}"##, .invalidValue(path: "light.opaqueSidebar", expected: "true or false")),
    ])
    func rejectsInvalidFiles(json: String, expected: ThemeImportError) {
        #expect(throws: expected) { try decode(json) }
        #expect(expected.errorDescription?.isEmpty == false)
    }

    @Test func rejectsHugeFiles() {
        let data = Data(repeating: 0x20, count: ThemeFile.maximumFileSize + 1)
        #expect(throws: ThemeImportError.fileTooLarge(bytes: data.count)) { try ThemeFile.decode(data) }
    }

    @Test func importsCatalogueStylePalettes() throws {
        let both = try decode("""
        {"light": {"accent": "#d7827e", "ink": "#575279", "surface": "#faf4ed", "semanticColors": {"diffAdded": "#40a02b"}},
         "dark": {"accent": "#ea9a97", "ink": "#e0def4", "surface": "#232136", "opaqueWindows": true}}
        """, name: "My Palette")
        #expect(both.name == "My Palette")
        #expect(both.id == "my-palette")
        #expect(both.dark?.opaqueSidebar == true)
        #expect(both.light?.success?.hex == "#40a02b")

        let single = try decode(##"{"accent": "#ff79c6", "ink": "#f8f8f2", "surface": "#282a36"}"##, name: "Night")
        #expect(single.schemes == [.dark])
    }

    @Test(arguments: Theme.builtIn.filter { !$0.isSystem })
    func exportThenImportIsLossless(theme: Theme) throws {
        let data = ThemeFile.encode(theme)
        let back = try ThemeFile.decode(data)
        #expect(back.id == theme.id)
        #expect(back.name == theme.name)
        #expect(back.light == theme.light)
        #expect(back.dark == theme.dark)
        for scheme in theme.schemes {
            #expect(back.resolved(for: scheme).tokens == theme.resolved(for: scheme).tokens)
        }
        // And exporting again gives identical bytes.
        #expect(ThemeFile.encode(back) == data)
    }

    @Test func customOverridesSurviveExport() throws {
        let theme = try decode(valid)
        let back = try ThemeFile.decode(ThemeFile.encode(theme))
        #expect(back == theme)
    }

    @Test func slugs() {
        #expect(ThemeFile.slug("Rosé Pine Moon") == "rose-pine-moon")
        #expect(ThemeFile.slug("  ** ") == "theme")
    }
}

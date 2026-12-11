import Foundation
import Testing
@testable import TetherTheme

/// The browser page (`Packages/TetherRemote/Web`) offers the same built-in themes as the Mac app.
/// It does not derive them itself: this test resolves every built-in palette theme with
/// `ThemeDeriver`, in each appearance it offers, and compares the result with the page's checked-in
/// copy, `src/lib/themes.generated.ts`. When the catalogue or the derivation changes, the test fails
/// until the copy is written again:
///
///     TETHER_WRITE_WEB_THEMES=1 swift test --filter WebThemeExportTests
///
/// run in `Packages/TetherTheme`, which rewrites the file (and still fails once, so a stale copy
/// never passes silently).
@Suite struct WebThemeExportTests {
    static let generatedFile = URL(filePath: #filePath)
        .deletingLastPathComponent() // TetherThemeTests
        .deletingLastPathComponent() // Tests
        .deletingLastPathComponent() // TetherTheme
        .deletingLastPathComponent() // Packages
        .appending(path: "TetherRemote/Web/src/lib/themes.generated.ts")

    struct Variant: Encodable {
        let variantName: String?
        let opaqueSidebar: Bool
        let tokens: [String: String]
    }

    struct Entry: Encodable {
        let id: String
        let name: String
        let light: Variant?
        let dark: Variant?
    }

    /// The page's copy of the catalogue: every built-in theme but System (the page's own default
    /// colours stand for it), in the order the Mac's Settings lists them.
    static func source() throws -> String {
        let entries = Theme.builtIn.filter { !$0.isSystem }.map { theme in
            func variant(_ scheme: ThemeScheme) -> Variant? {
                guard theme.offers(scheme) else { return nil }
                let resolved = theme.resolved(for: scheme)
                var tokens: [String: String] = [:]
                for token in ThemeToken.allCases {
                    tokens[token.rawValue] = resolved.tokens.rgb(token)!.hex
                }
                return Variant(variantName: resolved.variantName, opaqueSidebar: resolved.opaqueSidebar, tokens: tokens)
            }
            return Entry(id: theme.id, name: theme.name, light: variant(.light), dark: variant(.dark))
        }
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.prettyPrinted, .sortedKeys, .withoutEscapingSlashes]
        let json = String(decoding: try encoder.encode(entries), as: UTF8.self)
        return """
            // Generated from the Mac app's theme catalogue (Packages/TetherTheme) by
            // Packages/TetherTheme/Tests/TetherThemeTests/WebThemeExportTests.swift. Do not edit: run
            // `TETHER_WRITE_WEB_THEMES=1 swift test --filter WebThemeExportTests` in Packages/TetherTheme.

            import type { BuiltInTheme } from './themeTypes.ts';

            /** Every built-in theme but the default, with each appearance's tokens resolved. */
            export const BUILT_IN_THEMES: readonly BuiltInTheme[] = \(json);

            """
    }

    @Test func thePageHasTheCurrentCatalogue() throws {
        let expected = try Self.source()
        let current = try? String(contentsOf: Self.generatedFile, encoding: .utf8)
        if current != expected, ProcessInfo.processInfo.environment["TETHER_WRITE_WEB_THEMES"] == "1" {
            try expected.write(to: Self.generatedFile, atomically: true, encoding: .utf8)
        }
        #expect(
            current == expected,
            "\(Self.generatedFile.path) is out of date with the theme catalogue. Run TETHER_WRITE_WEB_THEMES=1 swift test --filter WebThemeExportTests in Packages/TetherTheme."
        )
    }
}

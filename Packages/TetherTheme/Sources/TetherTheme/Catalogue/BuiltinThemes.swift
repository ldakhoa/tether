import Foundation

extension Theme {
    /// Every theme that ships with the package: System first, then the rest by name.
    public static let builtIn: [Theme] = {
        var themes = paletteCatalogue + RosePine.themes
        themes.sort { $0.name.localizedStandardCompare($1.name) == .orderedAscending }
        return [.system] + themes
    }()

    /// The bundled palettes decoded through the same importer as user files, so a malformed entry
    /// fails the catalogue test instead of shipping.
    static let paletteCatalogue: [Theme] = {
        guard let entries = try? JSONSerialization.jsonObject(with: Data(builtinPaletteJSON.utf8)) as? [[String: Any]] else {
            assertionFailure("The bundled palette catalogue is not valid JSON")
            return []
        }
        return entries.compactMap { entry in
            do {
                return try ThemeFile.decodeCodexPalette(
                    entry, suggestedName: nil, id: entry["id"] as? String, source: .builtIn
                )
            } catch {
                assertionFailure("Bundled palette \(entry["id"] ?? "?") is invalid: \(error)")
                return nil
            }
        }
    }()

    /// The built-in theme with this id.
    public static func builtIn(id: String) -> Theme? {
        builtIn.first { $0.id == id }
    }
}

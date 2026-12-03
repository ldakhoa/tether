import Foundation
import Observation

/// Where `ThemeStore` keeps its choices. `UserDefaults` conforms; tests use `InMemoryThemeStorage`.
public protocol ThemeStorage: AnyObject {
    func string(forKey key: String) -> String?
    func data(forKey key: String) -> Data?
    func set(_ value: Any?, forKey key: String)
}

extension UserDefaults: ThemeStorage {}

/// A `ThemeStorage` that forgets everything when released.
public final class InMemoryThemeStorage: ThemeStorage {
    public private(set) var values: [String: Any] = [:]

    public init(_ values: [String: Any] = [:]) {
        self.values = values
    }

    public func string(forKey key: String) -> String? { values[key] as? String }
    public func data(forKey key: String) -> Data? { values[key] as? Data }
    public func set(_ value: Any?, forKey key: String) { values[key] = value }
}

/// The chosen theme and appearance, and the user's imported themes. One per app.
@Observable
@MainActor
public final class ThemeStore {
    public enum Keys {
        public static let themeID = "theme.selectedID"
        public static let appearance = "theme.appearance"
        public static let customThemes = "theme.customThemes"
    }

    /// Selecting an id that no longer exists falls back to System.
    public var selectedThemeID: String {
        didSet {
            guard selectedThemeID != oldValue else { return }
            storage.set(selectedThemeID, forKey: Keys.themeID)
        }
    }

    public var appearance: AppearancePreference {
        didSet {
            guard appearance != oldValue else { return }
            storage.set(appearance.rawValue, forKey: Keys.appearance)
        }
    }

    public private(set) var customThemes: [Theme]

    public let builtInThemes: [Theme]

    @ObservationIgnored private let storage: any ThemeStorage

    /// - Parameters:
    ///   - storage: where choices persist; `UserDefaults.standard` in the app.
    ///   - builtInThemes: the catalogue; tests may pass a smaller one.
    public init(storage: any ThemeStorage = UserDefaults.standard, builtInThemes: [Theme] = Theme.builtIn) {
        self.storage = storage
        self.builtInThemes = builtInThemes
        selectedThemeID = storage.string(forKey: Keys.themeID) ?? Theme.system.id
        appearance = storage.string(forKey: Keys.appearance).flatMap(AppearancePreference.init(rawValue:)) ?? .system
        customThemes = Self.loadCustomThemes(from: storage)
    }

    // MARK: Reading

    /// Built-in themes followed by custom ones (by name).
    public var themes: [Theme] { builtInThemes + customThemes }

    public var selectedTheme: Theme {
        theme(id: selectedThemeID) ?? .system
    }

    public func theme(id: String) -> Theme? {
        builtInThemes.first { $0.id == id } ?? customThemes.first { $0.id == id }
    }

    /// The appearance windows must use, or `nil` to follow macOS. A theme with only one appearance
    /// forces it whatever the preference says.
    public var forcedScheme: ThemeScheme? {
        selectedTheme.onlyScheme ?? appearance.forcedScheme
    }

    /// The selected theme for a window whose appearance is currently `scheme`.
    public func resolvedTheme(for scheme: ThemeScheme) -> ResolvedTheme {
        selectedTheme.resolved(for: forcedScheme ?? scheme)
    }

    /// Themes whose name, id or variant names contain `query` (all of them for an empty query).
    public func themes(matching query: String) -> [Theme] {
        let query = query.trimmingCharacters(in: .whitespaces)
        guard !query.isEmpty else { return themes }
        return themes.filter { theme in
            ([theme.name, theme.id] + theme.keywords).contains { $0.localizedStandardContains(query) }
        }
    }

    // MARK: Custom themes

    /// Validates and stores a theme file, and selects it. A theme whose id is already taken by a
    /// built-in theme gets a new id; one that matches a custom theme replaces it (re-importing an
    /// edited file updates it).
    @discardableResult
    public func importTheme(from data: Data, suggestedName: String? = nil) throws(ThemeImportError) -> Theme {
        var imported = try ThemeFile.decode(data, suggestedName: suggestedName)
        if builtInThemes.contains(where: { $0.id == imported.id }) {
            var number = 2
            while theme(id: "\(imported.id)-\(number)") != nil { number += 1 }
            imported = Theme(
                id: "\(imported.id)-\(number)", name: imported.name, source: .custom,
                light: imported.light, dark: imported.dark
            )
        }
        customThemes.removeAll { $0.id == imported.id }
        customThemes.append(imported)
        customThemes.sort { $0.name.localizedStandardCompare($1.name) == .orderedAscending }
        saveCustomThemes()
        selectedThemeID = imported.id
        return imported
    }

    /// The theme as a file; `nil` for System, which has no colours of its own.
    public func exportData(for theme: Theme) -> Data? {
        theme.isSystem ? nil : ThemeFile.encode(theme)
    }

    /// Removes a custom theme; built-in themes cannot be removed. Selecting falls back to System.
    public func deleteCustomTheme(id: String) {
        guard customThemes.contains(where: { $0.id == id }) else { return }
        customThemes.removeAll { $0.id == id }
        saveCustomThemes()
        if selectedThemeID == id { selectedThemeID = Theme.system.id }
    }

    private func saveCustomThemes() {
        let objects = customThemes.map(ThemeFile.jsonObject)
        let data = try? JSONSerialization.data(withJSONObject: objects, options: [.sortedKeys])
        storage.set(data, forKey: Keys.customThemes)
    }

    private static func loadCustomThemes(from storage: any ThemeStorage) -> [Theme] {
        guard let data = storage.data(forKey: Keys.customThemes),
            let objects = try? JSONSerialization.jsonObject(with: data) as? [[String: Any]]
        else { return [] }
        // A stored theme that no longer validates (a future format, a hand-edited default) is skipped
        // rather than failing the whole list.
        return objects.compactMap { object in
            guard let data = try? JSONSerialization.data(withJSONObject: object) else { return nil }
            return try? ThemeFile.decode(data)
        }
    }
}

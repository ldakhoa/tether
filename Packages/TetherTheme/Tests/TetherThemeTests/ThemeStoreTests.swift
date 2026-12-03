import Foundation
import Testing
@testable import TetherTheme

@MainActor
@Suite struct ThemeStoreTests {
    let harbour = Data("""
    {"format": "tether-theme", "version": 1, "name": "Harbour",
     "light": {"accent": "#1d6fb8", "ink": "#1c2430", "surface": "#f6f8fa"}}
    """.utf8)

    @Test func defaultsToSystemFollowingMacOS() {
        let store = ThemeStore(storage: InMemoryThemeStorage())
        #expect(store.selectedTheme.isSystem)
        #expect(store.appearance == .system)
        #expect(store.forcedScheme == nil)
        #expect(store.resolvedTheme(for: .dark).scheme == .dark)
    }

    @Test func persistsAcrossInstances() throws {
        let storage = InMemoryThemeStorage()
        let store = ThemeStore(storage: storage)
        store.selectedThemeID = "rose-pine-moon"
        store.appearance = .dark
        try store.importTheme(from: harbour)

        let reloaded = ThemeStore(storage: storage)
        #expect(reloaded.appearance == .dark)
        #expect(reloaded.selectedThemeID == "harbour")
        #expect(reloaded.customThemes.map(\.id) == ["harbour"])
        #expect(reloaded.customThemes == store.customThemes)

        reloaded.selectedThemeID = "rose-pine-moon"
        #expect(ThemeStore(storage: storage).selectedTheme.name == "Rosé Pine Moon")
    }

    @Test func worksWithUserDefaults() throws {
        let suite = "TetherThemeTests.\(UUID().uuidString)"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        ThemeStore(storage: defaults).selectedThemeID = "nord"
        #expect(ThemeStore(storage: defaults).selectedTheme.id == "nord")
    }

    @Test func unknownSelectionFallsBackToSystem() {
        let store = ThemeStore(storage: InMemoryThemeStorage([ThemeStore.Keys.themeID: "gone"]))
        #expect(store.selectedTheme.isSystem)
    }

    @Test func singleAppearanceThemesForceTheirAppearance() {
        let store = ThemeStore(storage: InMemoryThemeStorage())
        store.appearance = .light
        store.selectedThemeID = "dracula"
        #expect(store.forcedScheme == .dark)
        #expect(store.resolvedTheme(for: .light).scheme == .dark)
        store.selectedThemeID = "github"
        #expect(store.forcedScheme == .light)
        store.appearance = .system
        #expect(store.forcedScheme == nil)
    }

    @Test func importRenamesBuiltInCollisionsAndReplacesCustomOnes() throws {
        let store = ThemeStore(storage: InMemoryThemeStorage())
        let nord = try store.importTheme(from: ThemeFile.encode(Theme.builtIn(id: "nord")!))
        #expect(nord.id == "nord-2")
        #expect(nord.isCustom)
        try store.importTheme(from: harbour)
        try store.importTheme(from: harbour)
        #expect(store.customThemes.map(\.id) == ["harbour", "nord-2"])
    }

    @Test func failedImportChangesNothing() {
        let store = ThemeStore(storage: InMemoryThemeStorage())
        #expect(throws: ThemeImportError.notJSON) { try store.importTheme(from: Data("{".utf8)) }
        #expect(store.customThemes.isEmpty)
        #expect(store.selectedTheme.isSystem)
    }

    @Test func deleteRemovesCustomThemesOnly() throws {
        let store = ThemeStore(storage: InMemoryThemeStorage())
        try store.importTheme(from: harbour)
        store.deleteCustomTheme(id: "nord")
        #expect(store.theme(id: "nord") != nil)
        store.deleteCustomTheme(id: "harbour")
        #expect(store.customThemes.isEmpty)
        #expect(store.selectedTheme.isSystem)
    }

    @Test func searchMatchesNamesAndVariants() {
        let store = ThemeStore(storage: InMemoryThemeStorage())
        #expect(store.themes(matching: "dawn").map(\.id) == ["rose-pine", "rose-pine-moon"])
        #expect(store.themes(matching: "ROSÉ").count == 2)
        #expect(store.themes(matching: "").count == store.themes.count)
        #expect(store.exportData(for: .system) == nil)
    }
}

import AppKit
import Foundation
import TetherTheme

/// The app's one theme store.
@MainActor
enum AppThemes {
    /// The live app keeps the person's choice in `UserDefaults`. The demo, the test host and a
    /// `-DemoTheme` launch start from the saved choice (or the argument) but keep changes in
    /// memory, so a scripted run never changes the person's theme.
    static func makeStore(options: LaunchOptions, defaults: UserDefaults = .standard) -> ThemeStore {
        guard options.usesDemo || options.isTestHost || options.layout.themeID != nil else {
            return ThemeStore()
        }
        let storage = InMemoryThemeStorage()
        if !options.isTestHost {
            for key in [ThemeStore.Keys.themeID, ThemeStore.Keys.appearance, ThemeStore.Keys.customThemes] {
                if let value = defaults.object(forKey: key) { storage.set(value, forKey: key) }
            }
        }
        if let id = options.layout.themeID {
            storage.set(id, forKey: ThemeStore.Keys.themeID)
        }
        return ThemeStore(storage: storage)
    }

    /// Gives alerts, menus and panels the theme's forced appearance. A `-DemoAppearance` launch
    /// keeps its own appearance while the theme does not force one.
    static func applyAppearance(of store: ThemeStore, demoAppearance: NSAppearance.Name?) {
        if store.forcedScheme == nil, let demoAppearance {
            NSApp.appearance = NSAppearance(named: demoAppearance)
        } else {
            store.applyAppAppearance()
        }
    }
}

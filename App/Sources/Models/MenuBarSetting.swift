import Foundation
import Observation

/// Settings ▸ General ▸ Show Tether in the Menu Bar. Off until the person turns it on; remembered
/// in the live app, while the demo and the test host remember nothing (no `store`).
@MainActor
@Observable
final class MenuBarSetting {
    private(set) var isShown: Bool
    private let store: UserDefaults?

    /// - Parameters:
    ///   - store: where the choice is kept; nil keeps it in memory.
    ///   - shown: the state when the store holds no choice (`-DemoMenuBar YES` in the demo).
    ///   - headless: `tether headless` shows no item, whatever the person chose, and changes
    ///     nothing they chose.
    init(store: UserDefaults?, shown: Bool = false, headless: Bool = LaunchOptions.current.headless != nil) {
        self.store = headless ? nil : store
        isShown = headless ? false : store?.object(forKey: Preferences.showInMenuBar) as? Bool ?? shown
    }

    func setShown(_ shown: Bool) {
        guard shown != isShown else { return }
        isShown = shown
        store?.set(shown, forKey: Preferences.showInMenuBar)
    }
}

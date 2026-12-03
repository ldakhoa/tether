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
    init(store: UserDefaults?, shown: Bool = false) {
        self.store = store
        isShown = store?.object(forKey: Preferences.showInMenuBar) as? Bool ?? shown
    }

    func setShown(_ shown: Bool) {
        guard shown != isShown else { return }
        isShown = shown
        store?.set(shown, forKey: Preferences.showInMenuBar)
    }

    /// Whether closing the last window quits the app. Tether keeps running either way: with the
    /// item shown it lives on in the menu bar, and without it in the Dock, as it always has, so
    /// the MCP server and remote control outlive the window.
    static func terminatesAfterLastWindowClosed(menuBarShown: Bool) -> Bool {
        false
    }
}

import SwiftUI

/// The launch steps that need SwiftUI's window actions: open the main window when SwiftUI skipped
/// it, open the windows the demo arguments ask for, and take the snapshot `-DemoSnapshot` asks
/// for. They run once, from `AppDelegate.applicationDidFinishLaunching`, whether or not any window
/// or the menu bar item exists.
///
/// The actions come from `LaunchCommands`: the app's commands are built at every launch, even one
/// with no window, and their environment carries `openWindow` and `openSettings`. Nothing here
/// activates the app, so a launch in the background (`open -g`) stays there.
@MainActor
enum LaunchHook {
    private static var openWindow: OpenWindowAction?
    private static var openSettings: OpenSettingsAction?
    private static var started = false

    static func capture(openWindow: OpenWindowAction, openSettings: OpenSettingsAction) {
        guard self.openWindow == nil else { return }
        self.openWindow = openWindow
        self.openSettings = openSettings
    }

    /// Opens the main window, or brings it forward, from outside a view (a notification's click).
    /// False before the commands were built.
    @discardableResult
    static func openMainWindow() -> Bool {
        guard let openWindow else { return false }
        openWindow(id: WindowID.main)
        return true
    }

    static func run(model: AppModel) async {
        guard !started else { return }
        started = true
        // The commands are built around the time launching finishes.
        for _ in 0..<100 where openWindow == nil {
            try? await Task.sleep(for: .milliseconds(50))
        }
        guard let openWindow, let openSettings else {
            FileHandle.standardError.write(Data("Tether: no window actions at launch\n".utf8))
            return
        }
        await AppDelegate.presentMainWindowIfMissing { openWindow(id: WindowID.main) }
        await DemoLaunchState.openWindows(for: model, openWindow: openWindow, openSettings: openSettings)
        await LayoutLaunch.run(model: model)
    }
}

/// Hands the window actions to `LaunchHook`. Adds no menu items.
struct LaunchCommands: Commands {
    @Environment(\.openWindow) private var openWindow
    @Environment(\.openSettings) private var openSettings

    var body: some Commands {
        let _ = LaunchHook.capture(openWindow: openWindow, openSettings: openSettings)
        CommandGroup(after: .appSettings) {}
    }
}

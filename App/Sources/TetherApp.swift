import AppKit
import SwiftUI
import TetherCore
import TetherPhysical
import TetherTheme

@main
struct TetherApp: App {
    @NSApplicationDelegateAdaptor(AppDelegate.self) private var appDelegate
    @State private var model: AppModel
    @State private var themes: ThemeStore
    @State private var updates: UpdatesModel
    private let startsHidden: Bool

    init() {
        Preferences.register()
        let options = LaunchOptions.current
        let model = AppModel(environment: .make(for: options))
        // Read before `start()` so the launch and the server agree on the saved choice.
        startsHidden = options.startsHidden(serverEnabled: model.server.isEnabled)
        AppDelegate.startsHidden = startsHidden
        AppDelegate.prepareToQuit = model.environment.prepareToQuit
        DemoLaunchState.applySelection(to: model)
        model.start()
        // `tether headless`: events in the terminal, answers typed there or on notifications.
        HeadlessSession.startIfHeadless(model: model)
        let themes = AppThemes.makeStore(options: options)
        CompactWindowController.shared.configure(model: model, themes: themes)
        AppDelegate.themes = themes
        model.environment.appControl?.themes = themes
        AppDelegate.model = model
        // Never in a debug build, the test host, the demo or an agent's hidden launch.
        let updates = UpdatesModel.make(options: options, startsHidden: startsHidden)
        updates.start()
        _updates = State(initialValue: updates)
        _model = State(initialValue: model)
        _themes = State(initialValue: themes)
    }

    var body: some Scene {
        Window("Tether", id: WindowID.main) {
            MainView()
                .environment(model)
                .tetherTheme(themes, tintsControls: false)
                .onChange(of: themes.forcedScheme) {
                    AppThemes.applyAppearance(of: themes, demoAppearance: DemoLaunchState.appearanceName())
                }
        }
        .defaultSize(width: 1360, height: 850)
        .defaultLaunchBehavior(startsHidden ? .suppressed : .presented)
        // With restoration on, quitting while the window is closed (the app lives on in the menu
        // bar) makes the next launch come up with no window at all.
        .restorationBehavior(.disabled)
        .commands {
            SidebarCommands()
            DeviceCommands(model: model)
            LaunchCommands()
            AboutCommands()
            HelpCommands(model: model)
            UpdateCommands(updates: updates)
        }

        // "Open in New Window": one window per device, each with its own zoom and inspector.
        WindowGroup("Device", id: WindowID.device, for: DeviceID.self) { $deviceID in
            if let deviceID {
                DeviceWindowView(deviceID: deviceID)
                    .environment(model)
                    .tetherTheme(themes, tintsControls: false)
            }
        }
        .windowResizability(.contentMinSize)
        .restorationBehavior(.disabled)

        Settings {
            SettingsView(themes: themes)
                .environment(model)
                .environment(updates)
                .tetherTheme(themes, tintsControls: false)
        }
        .defaultSize(width: SettingsView.defaultWidth, height: SettingsView.defaultHeight)
        .windowResizability(.contentMinSize)

        // Opt-in: Settings ▸ General ▸ Show Tether in the Menu Bar.
        MenuBarExtra(isInserted: Binding(get: { model.menuBar.isShown }, set: { model.menuBar.setShown($0) })) {
            MenuBarContent()
                .environment(model)
                .tetherTheme(themes, tintsControls: false)
        } label: {
            MenuBarLabel()
                .environment(model)
        }
    }
}

final class AppDelegate: NSObject, NSApplicationDelegate {
    /// Set by `TetherApp` before the application finishes launching.
    @MainActor static var startsHidden = false
    /// Set by `TetherApp`: what must finish before the app quits. Run once.
    @MainActor static var prepareToQuit: (@Sendable () async -> Void)?
    /// Set by `TetherApp`: the theme store, for the appearance of alerts, menus and panels.
    @MainActor static var themes: ThemeStore?
    /// Set by `TetherApp`: the app's model, for the launch steps and the menu bar setting.
    @MainActor static var model: AppModel?

    @MainActor private static var checkedLaunchWindow = false

    /// Opens the main window once after launch if SwiftUI did not present it. With more than one
    /// window scene, SwiftUI sometimes launches with no window at all.
    @MainActor static func presentMainWindowIfMissing(_ open: () -> Void) async {
        guard !checkedLaunchWindow else { return }
        checkedLaunchWindow = true
        try? await Task.sleep(for: .milliseconds(500))
        guard !startsHidden,
              !NSApp.windows.contains(where: { $0.isVisible && $0.identifier?.rawValue.hasPrefix(WindowID.main) == true })
        else { return }
        open()
    }

    // The MCP server and remote control outlive the window, in the menu bar or the Dock.
    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool {
        // Headless there is no window to close; the run ends with quit, Control-C or `tether app quit`.
        if LaunchOptions.current.headless != nil { return false }
        return MenuBarSetting.terminatesAfterLastWindowClosed(menuBarShown: Self.model?.menuBar.isShown ?? false)
    }

    /// Lets `prepareToQuit` run first, for at most three seconds.
    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        guard let prepare = Self.prepareToQuit else { return .terminateNow }
        Self.prepareToQuit = nil
        Self.afterPreparing(prepare) {
            // A command for a real device that was still stopping when the time ran out.
            ChildProcesses.shared.killAllNow()
            NSApp.reply(toApplicationShouldTerminate: true)
        }
        return .terminateLater
    }

    /// Runs `prepare`, then `finish` on the main thread: when `prepare` returns, or after
    /// `patience` if it has not by then.
    ///
    /// AppKit waits for the answer in a run loop nested inside whatever asked the app to quit.
    /// When that is a job of the main queue (a task on the main actor), the queue runs nothing
    /// else until the app has quit, so neither the wait nor the answer may need it: they run off
    /// the main actor, and the answer comes back as a run-loop block, which the nested loop runs.
    /// Whatever in `prepare` needs the main actor then waits in vain, and `patience` ends it.
    nonisolated static func afterPreparing(
        _ prepare: @escaping @Sendable () async -> Void,
        patience: Duration = .seconds(3),
        finish: @escaping @MainActor @Sendable () -> Void
    ) {
        let (finished, signal) = AsyncStream<Void>.makeStream()
        Task.detached(priority: .userInitiated) {
            await prepare()
            signal.yield()
        }
        Task.detached(priority: .userInitiated) {
            try? await Task.sleep(for: patience)
            signal.yield()
        }
        Task.detached(priority: .userInitiated) {
            for await _ in finished { break }
            RunLoop.main.perform(inModes: [.common, .modalPanel]) {
                MainActor.assumeIsolated { finish() }
            }
            CFRunLoopWakeUp(CFRunLoopGetMain())
        }
    }

    func applicationWillFinishLaunching(_ notification: Notification) {
        // Headless: no Dock icon and no menu bar of its own.
        if LaunchOptions.current.headless != nil { NSApp.setActivationPolicy(LaunchOptions.current.activationPolicy) }
        if let themes = Self.themes {
            AppThemes.applyAppearance(of: themes, demoAppearance: DemoLaunchState.appearanceName())
        } else if let name = DemoLaunchState.appearanceName() {
            NSApp.appearance = NSAppearance(named: name)
        }
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        if let model = Self.model {
            Task { await LaunchHook.run(model: model) }
        }
        // Offers to move the app into the Applications folder, once the window is up. Never in a
        // development build, the demo or the test host (`MoveToApplications.decide`).
        if !Self.startsHidden {
            Task { @MainActor in
                try? await Task.sleep(for: .seconds(1))
                MoveToApplicationsAlert.offerAtLaunch()
            }
        }
        guard Self.startsHidden else {
            // An agent launches the app hidden; with the server off the user needs to see it.
            if LaunchOptions.current.launchedByAgent { NSApp.unhide(nil) }
            return
        }
        // SwiftUI still presents the only window scene despite `.suppressed`; close it before
        // it is seen. It reopens from the Dock, or from the menu bar item when that is shown.
        for window in NSApp.windows where window.identifier?.rawValue.hasPrefix(WindowID.main) == true {
            window.orderOut(nil)
            window.close()
        }
    }
}

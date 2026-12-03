import AppKit
import SwiftUI
import TetherTheme

// Shows the theme settings pane or a mock Tether window under a chosen theme, without interaction.
//
//   tether-theme-demo [--view window|settings] [--theme ID] [--appearance system|light|dark]
//                     [--width 1100] [--height 700] [--query TEXT] [--list]
//
// The app never activates or comes to the front: the window is ordered behind other windows and
// drawn as if key, so `screencapture -x -l <id>` gets the active look. It prints WINDOW_ID=<n> once
// the window is on screen. `--list` prints the catalogue and exits.

struct Options {
    var view = "window"
    var themeID = "system"
    var appearance = AppearancePreference.system
    var width: CGFloat?
    var height: CGFloat?
    var query: String?
    var list = false

    init(arguments: [String]) {
        var iterator = arguments.dropFirst().makeIterator()
        while let argument = iterator.next() {
            if argument == "--list" {
                list = true
                continue
            }
            let value = iterator.next() ?? ""
            switch argument {
            case "--view": view = value
            case "--theme": themeID = value
            case "--appearance": appearance = AppearancePreference(rawValue: value) ?? .system
            case "--width": width = Double(value).map { CGFloat($0) }
            case "--height": height = Double(value).map { CGFloat($0) }
            case "--query": query = value
            default:
                FileHandle.standardError.write(Data("Unknown option \(argument)\n".utf8))
                exit(2)
            }
        }
    }
}

/// Draws as the key window of an active app without the app activating.
final class DemoWindow: NSWindow {
    override var isKeyWindow: Bool { true }
    override var isMainWindow: Bool { true }
    override var canBecomeKey: Bool { true }
}

final class DemoDelegate: NSObject, NSApplicationDelegate {
    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { true }
}

struct SettingsDemo: View {
    let store: ThemeStore
    let query: String?

    var body: some View {
        ThemeSettingsView(store: store, initialQuery: query ?? "")
            .tetherTheme(store)
    }
}

MainActor.assumeIsolated {
    let options = Options(arguments: CommandLine.arguments)
    if options.list {
        for theme in Theme.builtIn {
            print("\(theme.id)\t\(theme.name)\t\(theme.schemes.map(\.rawValue).joined(separator: ","))")
        }
        exit(0)
    }
    guard Theme.builtIn(id: options.themeID) != nil else {
        FileHandle.standardError.write(Data("Unknown theme \(options.themeID); see --list\n".utf8))
        exit(2)
    }

    let app = NSApplication.shared
    let delegate = DemoDelegate()
    app.delegate = delegate
    // No Dock icon and no activation: the owner keeps working while screenshots are taken.
    app.setActivationPolicy(.accessory)

    let store = ThemeStore(storage: InMemoryThemeStorage())
    store.selectedThemeID = options.themeID
    store.appearance = options.appearance
    store.applyAppAppearance(to: app)

    let isSettings = options.view == "settings"
    let size = NSSize(width: options.width ?? (isSettings ? 680 : 1180), height: options.height ?? (isSettings ? 640 : 720))
    let window = DemoWindow(
        contentRect: NSRect(origin: .zero, size: size),
        styleMask: isSettings ? [.titled, .closable, .resizable] : [.titled, .closable, .resizable, .miniaturizable, .fullSizeContentView],
        backing: .buffered,
        defer: false
    )
    window.title = isSettings ? "Appearance" : "Tether"
    let root: AnyView = isSettings
        ? AnyView(SettingsDemo(store: store, query: options.query))
        : AnyView(MockWindow().tetherTheme(store))
    // The app never activates, so tell SwiftUI to draw controls as in the key window.
    let hostingView = NSHostingView(rootView: root.environment(\.controlActiveState, .key))
    hostingView.sizingOptions = [.minSize]
    if !isSettings { hostingView.sceneBridgingOptions = [.toolbars, .title] }
    window.contentView = hostingView
    window.setContentSize(size)
    window.center()
    window.orderBack(nil)

    Task { @MainActor in
        try? await Task.sleep(for: .milliseconds(900))
        print("WINDOW_ID=\(window.windowNumber)")
        fflush(stdout)
    }
    withExtendedLifetime(delegate) { app.run() }
}

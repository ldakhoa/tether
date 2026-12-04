import CoreGraphics
import Foundation
import TetherCore

struct LaunchOptions: Equatable, Sendable {
    /// Use the in-memory fakes instead of real devices.
    var usesDemo: Bool
    /// An agent started the app in the background.
    var launchedByAgent: Bool
    /// The app is hosting unit tests.
    var isTestHost: Bool

    /// Window size, panes, compact window, theme and snapshot asked for at launch. Empty in the
    /// unit-test host.
    var layout: LayoutLaunchOptions

    init(arguments: [String], environment: [String: String]) {
        // A unit test host must not touch real devices or pop a window.
        isTestHost = environment["XCTestConfigurationFilePath"] != nil
            || environment["XCTestSessionIdentifier"] != nil
        usesDemo = arguments.contains("--demo") || environment["TETHER_DEMO"] == "1" || isTestHost
        launchedByAgent = arguments.contains(Tether.launchedByAgentArgument) || isTestHost
        layout = isTestHost ? LayoutLaunchOptions() : LayoutLaunchOptions(arguments: arguments)
    }

    /// Whether to launch without a window. An agent's launch stays out of the way only while
    /// the server it wants is on; otherwise the user has to see the app to turn the server on.
    func startsHidden(serverEnabled: Bool) -> Bool {
        isTestHost || (launchedByAgent && serverEnabled)
    }

    static let current = LaunchOptions(
        arguments: ProcessInfo.processInfo.arguments,
        environment: ProcessInfo.processInfo.environment
    )
}

/// Launch arguments that put the windows in a given state and photograph them, so layout can be
/// checked without touching the pointer or the keyboard. Each takes the `-Name value` form.
///
/// - `-DemoWindowSize 700x600`: the main window's size in points (clamped to its minimum).
/// - `-DemoSidebar hidden` / `-DemoInspector hidden`: start with that pane closed.
/// - `-DemoCompact YES`: replace the main window with the compact window for the selected device.
/// - `-DemoTheme <id>`: select a theme (`system` for the default) before any window shows.
/// - `-DemoSettingsTab general|appearance|simulators|capture|agents|remote|advanced`: the pane Settings
///   opens on. The old tab names still work (`mcp` opens Agents).
/// - `-DemoSettingsSearch <text>`: start Settings with this search, to show it narrowing the list.
/// - `-DemoRemote on|pairing`: in the demo, turn remote control on; `pairing` also opens the
///   pairing sheet once Settings shows the Remote pane.
/// - `-DemoMenuBar YES`: show the menu bar item (it is off by default; the demo remembers neither).
/// - `-DemoSnapshot <path.png>`: once the windows have settled, render one window to a PNG,
///   write `<path>.json` beside it with the pane widths and toolbar overflow, then quit.
/// - `-DemoSnapshotWindow main|compact|device|settings|sheet|popover`: the window to render
///   (default `main`, or `compact` with `-DemoCompact YES`); `sheet` is the sheet open on any
///   window, `popover` the popover open on any window.
/// - `-DemoSnapshotDelay <seconds>`: how long to let the windows settle first (default 2.5).
struct LayoutLaunchOptions: Equatable, Sendable {
    enum SnapshotWindow: String, Sendable {
        case main, compact, device, settings, sheet, popover
    }

    enum RemoteDemo: String, Sendable {
        case on, pairing
    }

    var windowSize: CGSize?
    var showsSidebar: Bool?
    var showsInspector: Bool?
    var opensCompactWindow = false
    var themeID: String?
    var settingsTab: String?
    var settingsSearch: String?
    var remoteDemo: RemoteDemo?
    var showsMenuBar: Bool?
    var snapshotPath: String?
    var snapshotWindow: SnapshotWindow = .main
    var snapshotDelay: Double = 2.5

    init() {}

    init(arguments: [String]) {
        func value(_ name: String) -> String? {
            guard let index = arguments.firstIndex(of: "-\(name)"), arguments.indices.contains(index + 1) else { return nil }
            let value = arguments[index + 1]
            return value.isEmpty ? nil : value
        }
        func flag(_ name: String) -> Bool? {
            switch value(name)?.lowercased() {
            case "yes", "true", "1", "shown", "show": true
            case "no", "false", "0", "hidden", "hide": false
            default: nil
            }
        }
        windowSize = value("DemoWindowSize").flatMap(Self.size(from:))
        showsSidebar = flag("DemoSidebar")
        showsInspector = flag("DemoInspector")
        opensCompactWindow = flag("DemoCompact") ?? false
        themeID = value("DemoTheme")?.lowercased()
        settingsTab = value("DemoSettingsTab")?.lowercased()
        settingsSearch = value("DemoSettingsSearch")
        remoteDemo = value("DemoRemote").flatMap { RemoteDemo(rawValue: $0.lowercased()) }
        showsMenuBar = flag("DemoMenuBar")
        snapshotPath = value("DemoSnapshot")
        snapshotWindow = value("DemoSnapshotWindow").flatMap { SnapshotWindow(rawValue: $0.lowercased()) }
            ?? (opensCompactWindow ? .compact : .main)
        if let delay = value("DemoSnapshotDelay").flatMap(Double.init), delay >= 0 { snapshotDelay = delay }
    }

    /// "700x600" or "700×600".
    static func size(from text: String) -> CGSize? {
        let parts = text.lowercased().split(whereSeparator: { $0 == "x" || $0 == "×" })
        guard parts.count == 2, let width = Double(parts[0]), let height = Double(parts[1]), width > 0, height > 0 else { return nil }
        return CGSize(width: width, height: height)
    }
}

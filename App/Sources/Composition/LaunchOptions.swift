import AppKit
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
    /// `tether headless`: no window, Dock icon or menu bar item, and the MCP server on for the
    /// whole run. Never in the unit-test host.
    var headless: HeadlessOptions?

    /// Window size, panes, compact window, theme and snapshot asked for at launch. Empty in the
    /// unit-test host.
    var layout: LayoutLaunchOptions

    init(arguments: [String], environment: [String: String]) {
        // A unit test host must not touch real devices or pop a window.
        isTestHost = environment["XCTestConfigurationFilePath"] != nil
            || environment["XCTestSessionIdentifier"] != nil
        usesDemo = arguments.contains("--demo") || environment["TETHER_DEMO"] == "1" || isTestHost
        launchedByAgent = arguments.contains(Tether.launchedByAgentArgument) || isTestHost
        headless = isTestHost ? nil : HeadlessOptions(arguments: arguments)
        layout = isTestHost ? LayoutLaunchOptions() : LayoutLaunchOptions(arguments: arguments)
    }

    /// Whether to launch without a window. An agent's launch stays out of the way only while
    /// the server it wants is on; otherwise the user has to see the app to turn the server on.
    func startsHidden(serverEnabled: Bool) -> Bool {
        isTestHost || headless != nil || (launchedByAgent && serverEnabled)
    }

    /// Headless: no Dock icon and no menu bar of its own (an accessory app shows neither).
    var activationPolicy: NSApplication.ActivationPolicy {
        headless == nil ? .regular : .accessory
    }

    static let current = LaunchOptions(
        arguments: ProcessInfo.processInfo.arguments,
        environment: ProcessInfo.processInfo.environment
    )
}

/// What `tether headless` asked for. The `tether` command checks the options and starts the
/// app's executable with these arguments (`Core/crates/tether-cli/src/headless.rs`).
///
/// - `--headless`: run headless. Without the rest: events on stdout as text, answers on stdin,
///   Mac notifications for approvals and requests.
/// - `--detached`: no terminal (`tether app open --headless`, `tether-mcp --headless`): events go
///   to `~/Library/Logs/Tether/Headless.log` and answers come only from notifications.
/// - `--headless-json`: one JSON object per event.
/// - `--headless-verbose`: the app's log too.
/// - `--headless-allow open_url,install_app`: run these tools without asking, for this run.
/// - `--headless-no-notifications`: answers come only from the terminal.
/// - `--headless-remote-browser`: turn remote control in a web browser on for this run, with
///   `--headless-remote-network` (serve the page on the local network too),
///   `--headless-remote-tailscale` (let the Mac's Tailscale tailnet in too) and
///   `--headless-remote-hosts a,b` (host names a proxy uses for the page).
struct HeadlessOptions: Equatable, Sendable {
    /// `tether headless --remote-browser`: what to turn on for this run.
    struct RemoteBrowser: Equatable, Sendable {
        var network = false
        var tailscale = false
        var allowedHosts: [String] = []
    }

    static let argument = "--headless"
    static let detachedArgument = "--detached"
    static let jsonArgument = "--headless-json"
    static let verboseArgument = "--headless-verbose"
    static let allowArgument = "--headless-allow"
    static let noNotificationsArgument = "--headless-no-notifications"
    static let remoteBrowserArgument = "--headless-remote-browser"
    static let remoteNetworkArgument = "--headless-remote-network"
    static let remoteTailscaleArgument = "--headless-remote-tailscale"
    static let remoteHostsArgument = "--headless-remote-hosts"
    /// Inside the home folder: `Library/Logs/Tether/Headless.log` for the release, the running
    /// build's own folder otherwise.
    static let logPath = Tether.identity.headlessLogPath

    /// A terminal started it: events go to stdout and answers come from stdin.
    var hasTerminal: Bool
    var json: Bool
    var verbose: Bool
    var postsNotifications: Bool
    /// Tool names to run without asking for this run.
    var allowedTools: [String]
    /// Remote control in a web browser, on for this run; nil leaves it to the person's settings.
    var remoteBrowser: RemoteBrowser?

    init(
        hasTerminal: Bool = true, json: Bool = false, verbose: Bool = false, postsNotifications: Bool = true,
        allowedTools: [String] = [], remoteBrowser: RemoteBrowser? = nil
    ) {
        self.hasTerminal = hasTerminal
        self.json = json
        self.verbose = verbose
        self.postsNotifications = postsNotifications
        self.allowedTools = allowedTools
        self.remoteBrowser = remoteBrowser
    }

    /// Nil unless `--headless` is among the arguments.
    init?(arguments: [String]) {
        guard arguments.contains(Self.argument) else { return nil }
        hasTerminal = !arguments.contains(Self.detachedArgument)
        json = arguments.contains(Self.jsonArgument)
        verbose = arguments.contains(Self.verboseArgument)
        // Without a terminal the notifications are the only way to answer.
        postsNotifications = !hasTerminal || !arguments.contains(Self.noNotificationsArgument)
        allowedTools = Self.list(after: Self.allowArgument, in: arguments)
        remoteBrowser = arguments.contains(Self.remoteBrowserArgument)
            ? RemoteBrowser(
                network: arguments.contains(Self.remoteNetworkArgument),
                tailscale: arguments.contains(Self.remoteTailscaleArgument),
                allowedHosts: Self.list(after: Self.remoteHostsArgument, in: arguments)
            )
            : nil
    }

    /// The comma-separated values after `name`, trimmed; empty when `name` is missing.
    private static func list(after name: String, in arguments: [String]) -> [String] {
        guard let index = arguments.firstIndex(of: name), arguments.indices.contains(index + 1) else { return [] }
        return arguments[index + 1].split(separator: ",")
            .map { $0.trimmingCharacters(in: .whitespaces) }
            .filter { !$0.isEmpty }
    }

    /// Where a run without a terminal writes its events.
    static func logURL(home: URL = URL(filePath: NSHomeDirectory(), directoryHint: .isDirectory)) -> URL {
        home.appending(path: logPath)
    }
}

/// Launch arguments that put the windows in a given state and photograph them, so layout can be
/// checked without touching the pointer or the keyboard. Each takes the `-Name value` form.
///
/// - `-DemoWindowSize 700x600`: the main window's size in points (clamped to its minimum).
/// - `-DemoSidebar hidden` / `-DemoInspector hidden`: start with that pane closed.
/// - `-DemoCompact YES`: replace the main window with the compact window for the selected device.
/// - `-DemoCanvas YES`: open the main window on the device canvas, with four running devices of
///   different kinds (see `DemoContent`).
/// - `-DemoTheme <id>`: select a theme (`system` for the default) before any window shows.
/// - `-DemoSettingsTab general|appearance|simulators|capture|agents|remote|advanced`: the pane Settings
///   opens on. The old tab names still work (`mcp` opens Agents).
/// - `-DemoSettingsSearch <text>`: start Settings with this search, to show it narrowing the list.
/// - `-DemoRemote on|pairing|member`: in the demo, turn remote control on; `pairing` also opens
///   the pairing sheet once Settings shows the Remote pane, and `member` then has a hub member's
///   code replace the sheet's.
/// - `-DemoMenuBar YES`: show the menu bar item (it is off by default; the demo remembers neither).
/// - `-DemoSnapshot <path.png>`: once the windows have settled, render one window to a PNG,
///   write `<path>.json` beside it with the pane widths and toolbar overflow, then quit.
/// - `-DemoSnapshotWindow main|compact|device|settings|sheet|popover|views`: the window to render
///   (default `main`, or `compact` with `-DemoCompact YES`); `sheet` is the sheet open on any
///   window, `popover` the popover open on any window, `views` the View Inspector window
///   (`-DemoOpenViewInspector YES` opens it).
/// - `-DemoSnapshotDelay <seconds>`: how long to let the windows settle first (default 2.5).
/// - `-DemoFoldClip <folder>`: once the windows have settled, unfold and fold the selected
///   foldable in the main window and write every frame of that window to the folder as a PNG,
///   with `timing.txt`, then quit (see `FoldClip`; `-DemoDuo YES` lists a foldable).
struct LayoutLaunchOptions: Equatable, Sendable {
    enum SnapshotWindow: String, Sendable {
        case main, compact, device, settings, sheet, popover, views
    }

    enum RemoteDemo: String, Sendable {
        case on, pairing, member
    }

    var windowSize: CGSize?
    var showsSidebar: Bool?
    var showsInspector: Bool?
    var opensCompactWindow = false
    var opensDeviceCanvas = false
    var themeID: String?
    var settingsTab: String?
    var settingsSearch: String?
    var remoteDemo: RemoteDemo?
    var showsMenuBar: Bool?
    var snapshotPath: String?
    var snapshotWindow: SnapshotWindow = .main
    var snapshotDelay: Double = 2.5
    var foldClipFolder: String?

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
        opensDeviceCanvas = flag("DemoCanvas") ?? false
        themeID = value("DemoTheme")?.lowercased()
        settingsTab = value("DemoSettingsTab")?.lowercased()
        settingsSearch = value("DemoSettingsSearch")
        remoteDemo = value("DemoRemote").flatMap { RemoteDemo(rawValue: $0.lowercased()) }
        showsMenuBar = flag("DemoMenuBar")
        snapshotPath = value("DemoSnapshot")
        snapshotWindow = value("DemoSnapshotWindow").flatMap { SnapshotWindow(rawValue: $0.lowercased()) }
            ?? (opensCompactWindow ? .compact : .main)
        if let delay = value("DemoSnapshotDelay").flatMap(Double.init), delay >= 0 { snapshotDelay = delay }
        foldClipFolder = value("DemoFoldClip")
    }

    /// "700x600" or "700×600".
    static func size(from text: String) -> CGSize? {
        let parts = text.lowercased().split(whereSeparator: { $0 == "x" || $0 == "×" })
        guard parts.count == 2, let width = Double(parts[0]), let height = Double(parts[1]), width > 0, height > 0 else { return nil }
        return CGSize(width: width, height: height)
    }
}
